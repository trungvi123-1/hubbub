//! Runs plugins written as scripts.
//!
//! This crate is compiled to WebAssembly and built into the server. That locks a stranger's script in twice: the Rhai
//! interpreter lets it touch nothing but the functions in [`api`], and the interpreter itself sits in a WebAssembly
//! machine with limits on memory and computing.

mod api;

use std::{collections::HashMap, rc::Rc};

use hubbub_protocol::plugin::{HostCall, Invocation, PluginEvent, PluginOutput};
use rhai::{AST, CallFnOptions, Dynamic, Engine, EvalAltResult, Map, Position, Scope};
use serde_json::Value;

/// How a script asks the server for something. Tests put a stand-in here.
pub type Host = Rc<dyn Fn(HostCall) -> Result<Value, String>>;

#[cfg(target_arch = "wasm32")]
hubbub_plugin_sdk::plugin! {
    manifest: "",
    run: run_in_sandbox,
}

#[cfg(target_arch = "wasm32")]
fn run_in_sandbox(input: Invocation) -> Result<PluginOutput, String> {
    run(input, Rc::new(|call| hubbub_plugin_sdk::raw_call(&call)))
}

pub fn run(input: Invocation, host: Host) -> Result<PluginOutput, String> {
    let source = input.script.as_deref().ok_or("The plugin has no source code")?;

    let mut engine = Engine::new();
    engine
        .set_max_call_levels(32)
        .set_max_expr_depths(64, 64)
        .set_max_string_size(256 * 1024)
        .set_max_array_size(10_000)
        .set_max_map_size(10_000)
        .disable_symbol("eval");
    api::register(&mut engine, host, &input);

    let ast = engine.compile(source).map_err(|e| at_line(e.position(), &e.err_type().to_string()))?;
    let entry = match input.event {
        PluginEvent::Command { .. } => "command",
        PluginEvent::Action { .. } => "action",
        PluginEvent::Message { .. } => "message",
    };
    if !defines(&ast, entry) {
        return Err(format!("The plugin is missing the function `fn {entry}(ctx) {{ … }}`"));
    }

    share_top_level(&mut engine, &ast)?;
    let result: Dynamic = engine
        .call_fn_with_options(
            CallFnOptions::new().eval_ast(false),
            &mut Scope::new(),
            &ast,
            entry,
            (context(&input)?,),
        )
        .map_err(|e| explain(&e))?;
    into_output(result)
}

/// Lets every function read the `const` and `let` declared at the top level.
///
/// Functions in Rhai see nothing outside themselves, while anyone who knows another language (AI included) writes
/// `const SIZE = 10;` at the top of the file and uses it everywhere.
fn share_top_level(engine: &mut Engine, ast: &AST) -> Result<(), String> {
    let mut scope = Scope::new();
    engine.run_ast_with_scope(&mut scope, ast).map_err(|e| explain(&e))?;
    let shared: HashMap<String, Dynamic> =
        scope.iter_raw().map(|(name, _, value)| (name.to_owned(), value.clone())).collect();
    #[allow(deprecated, reason = "this API may still change, but there is no other way")]
    engine.on_var(move |name, _, context| {
        Ok(if context.scope().contains(name) { None } else { shared.get(name).cloned() })
    });
    Ok(())
}

fn defines(ast: &AST, name: &str) -> bool {
    ast.iter_functions().any(|f| f.name == name && f.params.len() == 1)
}

/// What a script gets to know, as the variable `ctx`.
fn context(input: &Invocation) -> Result<Dynamic, String> {
    let mut ctx = Map::new();
    let mut put = |key: &str, value: Dynamic| {
        ctx.insert(key.into(), value);
    };

    let person = |p: &hubbub_protocol::plugin::Person| -> Dynamic {
        let mut map = Map::new();
        map.insert("id".into(), p.id.clone().into());
        map.insert("name".into(), p.name.clone().into());
        map.into()
    };
    put("me", person(&input.actor));
    put("owner", person(&input.owner));
    put("is_owner", (input.actor.id == input.owner.id).into());
    put("chat", input.chat_kind.as_str().into());
    put("lang", input.lang.code().into());
    put("now", input.now.into());
    put("state", rhai::serde::to_dynamic(&input.state).map_err(|e| explain(&e))?);

    match &input.event {
        PluginEvent::Command { name, args } => {
            put("command", name.clone().into());
            put("args", args.trim().to_owned().into());
            let words: rhai::Array = args.split_whitespace().map(|w| w.to_owned().into()).collect();
            put("words", words.into());
        }
        PluginEvent::Action { id, value } => {
            put("action", id.clone().into());
            put("value", value.clone().into());
        }
        PluginEvent::Message { id, text, author } => {
            put("action", id.clone().into());
            put("text", text.clone().into());
            put("author", author.clone().into());
        }
    }
    Ok(ctx.into())
}

fn into_output(result: Dynamic) -> Result<PluginOutput, String> {
    if result.is_unit() {
        return Ok(PluginOutput::default());
    }
    if result.is_string() {
        return Ok(PluginOutput { text: result.into_string().ok(), ..Default::default() });
    }
    if !result.is_map() {
        let found = result.type_name();
        return Err(format!("The function must return a string or #{{ text: …, card: … }}, not {found}"));
    }
    let known = ["text", "card", "state", "whisper", "draft", "toast"];
    if let Some(map) = result.read_lock::<Map>()
        && let Some(unknown) = map.keys().find(|k| !known.contains(&k.as_str()))
    {
        return Err(format!("The result has an unknown field \"{unknown}\". Use only: {}", known.join(", ")));
    }
    rhai::serde::from_dynamic(&result).map_err(|e| format!("The result does not have the right shape: {e}"))
}

/// A runtime error with its line number, so whoever wrote the script (or the AI) knows where to look.
fn explain(error: &EvalAltResult) -> String {
    let mut inner = error;
    let mut position = error.position();
    while let EvalAltResult::ErrorInFunctionCall(_, _, cause, _) = inner {
        inner = cause;
        if !inner.position().is_none() {
            position = inner.position();
        }
    }
    let message = match inner {
        EvalAltResult::ErrorRuntime(value, _) if value.is_string() => value.to_string(),
        EvalAltResult::ErrorFunctionNotFound(signature, _) => format!("There is no function {signature}"),
        EvalAltResult::ErrorVariableNotFound(name, _) => format!("There is no variable {name}"),
        EvalAltResult::ErrorStackOverflow(_) => "Functions call each other too deeply".to_owned(),
        EvalAltResult::ErrorDataTooLarge(..) => "The data is larger than a plugin may have".to_owned(),
        EvalAltResult::ErrorIndexNotFound(index, _) => format!("There is no element {index}"),
        EvalAltResult::ErrorArrayBounds(size, index, _) => {
            format!("The list has {size} elements, there is no position {index}")
        }
        EvalAltResult::ErrorMismatchDataType(expected, found, _) => {
            format!("Expected {expected} but got {found}")
        }
        other => {
            let mut text = other.to_string();
            // Rhai adds "(line 3, position 5)" itself, and the line number is already there.
            if let Some(at) = text.rfind(" (line ") {
                text.truncate(at);
            }
            text
        }
    };
    at_line(position, &message)
}

fn at_line(position: Position, message: &str) -> String {
    match position.line() {
        Some(line) => format!("Line {line}: {message}"),
        None => message.to_owned(),
    }
}
