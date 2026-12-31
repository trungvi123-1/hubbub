//! The sandbox: the only place where other people's code runs.
//!
//! Every run gets a brand new WebAssembly machine without files, network, clock or environment variables. The only
//! door out is `hubbub.call`, and the server decides whether to do what is asked. Endless loops run out of fuel, and
//! memory has a hard limit.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use hubbub_plugin_sdk::Reply;
use hubbub_protocol::{
    Uuid,
    plugin::{HostCall, HostReply, Invocation, Manifest, PluginOutput},
};
use serde_json::Value;
use tokio::sync::Semaphore;
use wasmi::{
    Caller, CompilationMode, Config, EnforcedLimits, Engine, Error, Linker, Memory, Module, Store, StoreLimits,
    StoreLimitsBuilder, TrapCode,
};

use crate::locale;

static SCRIPT_RUNNER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/script-runner.wasm"));

/// How much one run may compute, about half a second on an ordinary computer.
const FUEL: u64 = 400_000_000;
const MEMORY: usize = 32 * 1024 * 1024;
const MAX_REQUEST: usize = 512 * 1024;
const MAX_REPLY: usize = 1024 * 1024;
const MAX_CALLS: u32 = 64;
const MAX_LOGS: usize = 100;
/// How many plugins run at the same time on one server.
const PARALLEL: usize = 32;
const CACHED_MODULES: usize = 128;

pub struct PluginHost {
    /// For Hubbub's own script runner.
    trusted: Engine,
    runner: Module,
    /// For uploaded modules, with tighter limits on their structure.
    strict: Engine,
    modules: Mutex<HashMap<(Uuid, i32), Module>>,
    permits: Arc<Semaphore>,
}

/// What to run.
pub enum Code {
    Script(String),
    Wasm { plugin: Uuid, version: i32, bytes: Vec<u8> },
}

/// Does what a plugin asks for. Every permission check is in there.
pub type Services = Box<dyn FnMut(HostCall) -> Result<Value, String> + Send>;

#[derive(Debug)]
pub struct Report {
    pub result: Result<PluginOutput, String>,
    pub logs: Vec<String>,
    pub fuel_percent: u32,
    pub elapsed: Duration,
}

struct Guest {
    limits: StoreLimits,
    services: Services,
    /// The answer waiting to be picked up by the plugin.
    answer: Vec<u8>,
    logs: Vec<String>,
    calls: u32,
}

fn config(limits: Option<EnforcedLimits>) -> Config {
    let mut config = Config::default();
    config.consume_fuel(true).compilation_mode(CompilationMode::LazyTranslation).ignore_custom_sections(false);
    config.wasm_memory64(false).wasm_multi_memory(false).allow_start_fn(false);
    if let Some(limits) = limits {
        config.enforced_limits(limits);
    }
    config
}

impl PluginHost {
    pub fn new() -> Result<Self> {
        let trusted = Engine::new(&config(None));
        let runner = Module::new(&trusted, SCRIPT_RUNNER).context("the plugin runner is damaged")?;
        Ok(Self {
            trusted,
            runner,
            strict: Engine::new(&config(Some(EnforcedLimits::strict()))),
            modules: Mutex::default(),
            permits: Arc::new(Semaphore::new(PARALLEL)),
        })
    }

    /// Checks a freshly uploaded `.wasm` file and reads its introduction.
    pub fn inspect(&self, bytes: &[u8]) -> Result<Manifest, String> {
        let module = Module::new(&self.strict, bytes)
            .map_err(|error| t!("This is not a valid WebAssembly file: {error}", error))?;
        for name in ["memory", "hubbub_alloc", "hubbub_run"] {
            if !module.exports().any(|e| e.name() == name) {
                return Err(t!("“{name}” is missing. The plugin has to be written with hubbub-plugin-sdk", name));
            }
        }
        if let Some(import) = module.imports().find(|i| i.module() != "hubbub") {
            return Err(t!(
                "The plugin needs “{name}”, which does not exist in the sandbox. Compile it for wasm32-unknown-unknown",
                name = format!("{}.{}", import.module(), import.name())
            ));
        }
        let manifest = module
            .custom_sections()
            .find(|s| s.name() == "hubbub")
            .ok_or(t!("This file has no plugin introduction"))?;
        let text = std::str::from_utf8(manifest.data()).map_err(|_| t!("The introduction is not UTF-8"))?;
        Manifest::parse(text)
    }

    fn module(&self, code: &Code) -> Result<(Engine, Module), String> {
        let Code::Wasm { plugin, version, bytes } = code else {
            return Ok((self.trusted.clone(), self.runner.clone()));
        };
        let key = (*plugin, *version);
        if let Some(module) = self.modules.lock().unwrap().get(&key) {
            return Ok((self.strict.clone(), module.clone()));
        }
        let module =
            Module::new(&self.strict, bytes).map_err(|error| t!("The plugin is damaged: {error}", error))?;
        let mut cache = self.modules.lock().unwrap();
        if cache.len() >= CACHED_MODULES {
            cache.clear();
        }
        cache.insert(key, module.clone());
        Ok((self.strict.clone(), module))
    }

    pub async fn run(&self, code: Code, mut input: Invocation, services: Services) -> Report {
        let _permit = self.permits.acquire().await.expect("the semaphore never closes");
        let started = Instant::now();
        let (engine, module) = match self.module(&code) {
            Ok(found) => found,
            Err(error) => return Report::failed(error, started),
        };
        if let Code::Script(source) = code {
            input.script = Some(source);
        }
        // The interpreter needs the processor and may wait for AI, so it must not hold up asynchronous work.
        tokio::task::spawn_blocking(locale::keep_blocking(move || {
            run_blocking(&engine, &module, &input, services, started)
        }))
        .await
        .unwrap_or_else(|_| Report::failed(t!("The plugin broke the sandbox").into(), started))
    }
}

impl Report {
    fn failed(error: String, started: Instant) -> Self {
        Self { result: Err(error), logs: Vec::new(), fuel_percent: 0, elapsed: started.elapsed() }
    }
}

fn run_blocking(
    engine: &Engine,
    module: &Module,
    input: &Invocation,
    services: Services,
    started: Instant,
) -> Report {
    let guest = Guest {
        limits: StoreLimitsBuilder::new()
            .memory_size(MEMORY)
            .table_elements(50_000)
            .instances(1)
            .memories(1)
            .tables(4)
            .trap_on_grow_failure(true)
            .build(),
        services,
        answer: Vec::new(),
        logs: Vec::new(),
        calls: 0,
    };
    let mut store = Store::new(engine, guest);
    store.limiter(|guest| &mut guest.limits);
    let result = execute(&mut store, module, input).unwrap_or_else(|error| Err(explain(&error)));
    let left = store.get_fuel().unwrap_or_default();
    Report {
        result,
        fuel_percent: ((FUEL - left.min(FUEL)) * 100).div_ceil(FUEL) as u32,
        logs: store.into_data().logs,
        elapsed: started.elapsed(),
    }
}

fn execute(
    store: &mut Store<Guest>,
    module: &Module,
    input: &Invocation,
) -> Result<Result<PluginOutput, String>, Error> {
    store.set_fuel(FUEL)?;
    let mut linker = Linker::<Guest>::new(store.engine());
    linker.func_wrap("hubbub", "call", host_call)?.func_wrap("hubbub", "take", host_take)?;
    let instance = linker.instantiate_and_start(&mut *store, module)?;
    let memory = instance.get_memory(&*store, "memory").ok_or_else(|| Error::new("the plugin has no memory"))?;
    let alloc = instance.get_typed_func::<u32, u32>(&*store, "hubbub_alloc")?;
    let run = instance.get_typed_func::<(u32, u32), u64>(&*store, "hubbub_run")?;

    let request = serde_json::to_vec(input).map_err(|e| Error::new(e.to_string()))?;
    let at = alloc.call(&mut *store, request.len() as u32)?;
    memory.write(&mut *store, at as usize, &request)?;
    let packed = run.call(&mut *store, (at, request.len() as u32))?;

    let (at, len) = ((packed >> 32) as usize, (packed & 0xffff_ffff) as usize);
    if len > MAX_REPLY {
        return Ok(Err(t!("The plugin’s result is too large").into()));
    }
    let mut reply = vec![0; len];
    memory.read(&*store, at, &mut reply)?;
    Ok(match serde_json::from_slice(&reply) {
        Ok(Reply::Ok(output)) => check(output),
        Ok(Reply::Err(message)) => Err(message.chars().take(600).collect()),
        Err(error) => Err(t!("The plugin returned something Hubbub cannot read: {error}", error)),
    })
}

/// The result comes from a stranger's code, so check its size before using it.
fn check(output: PluginOutput) -> Result<PluginOutput, String> {
    use hubbub_protocol::limits::MESSAGE_MAX;
    for (name, text) in [("text", &output.text), ("whisper", &output.whisper), ("draft", &output.draft)] {
        if text.as_ref().is_some_and(|t| t.chars().count() > MESSAGE_MAX) {
            return Err(t!("“{name}” is longer than {max} characters", name, max = MESSAGE_MAX));
        }
    }
    if output.toast.as_ref().is_some_and(|t| t.chars().count() > 200) {
        return Err(t!("“{name}” is longer than {max} characters", name = "toast", max = 200));
    }
    if let Some(card) = &output.card {
        card.check()?;
    }
    if output.state.as_ref().is_some_and(|s| s.to_string().len() > 64 * 1024) {
        return Err(t!("“state” is larger than 64 KB").into());
    }
    Ok(output)
}

fn memory_of(caller: &Caller<'_, Guest>) -> Result<Memory, Error> {
    caller.get_export("memory").and_then(|e| e.into_memory()).ok_or_else(|| Error::new("the plugin has no memory"))
}

/// `hubbub.call(ptr, len) -> len`: the plugin asks the server for something.
fn host_call(mut caller: Caller<'_, Guest>, at: u32, len: u32) -> Result<u32, Error> {
    if len as usize > MAX_REQUEST {
        return Err(Error::new("the plugin's request is too large"));
    }
    let mut request = vec![0; len as usize];
    memory_of(&caller)?.read(&caller, at as usize, &mut request)?;

    let guest = caller.data_mut();
    let reply = match serde_json::from_slice(&request) {
        Err(error) => HostReply::Err(t!("The request makes no sense: {error}", error)),
        Ok(HostCall::Log { text }) => {
            if guest.logs.len() < MAX_LOGS {
                guest.logs.push(text.chars().take(500).collect());
            }
            HostReply::Ok(Value::Null)
        }
        Ok(call) => {
            guest.calls += 1;
            if guest.calls > MAX_CALLS {
                HostReply::Err(t!("A plugin can ask for {max} things in one run", max = MAX_CALLS))
            } else {
                match (guest.services)(call) {
                    Ok(value) => HostReply::Ok(value),
                    Err(message) => HostReply::Err(message),
                }
            }
        }
    };
    guest.answer = serde_json::to_vec(&reply).map_err(|e| Error::new(e.to_string()))?;
    Ok(guest.answer.len() as u32)
}

/// `hubbub.take(ptr)`: copies the answer into the plugin's memory.
fn host_take(mut caller: Caller<'_, Guest>, at: u32) -> Result<(), Error> {
    let answer = std::mem::take(&mut caller.data_mut().answer);
    memory_of(&caller)?.write(&mut caller, at as usize, &answer)?;
    Ok(())
}

fn explain(error: &Error) -> String {
    match error.as_trap_code() {
        Some(TrapCode::OutOfFuel) => t!("The plugin ran for too long and was stopped").into(),
        Some(TrapCode::StackOverflow) => t!("The plugin calls functions inside functions too deeply").into(),
        Some(TrapCode::GrowthOperationLimited) => t!("The plugin used more than 32 MB of memory").into(),
        Some(_) => t!("The plugin crashed").into(),
        None => t!("The plugin could not run: {error}", error),
    }
}
