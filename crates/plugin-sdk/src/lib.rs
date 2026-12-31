//! Write plugins for Hubbub in Rust.
//!
//! ```ignore
//! use hubbub_plugin_sdk::prelude::*;
//!
//! hubbub_plugin_sdk::plugin! {
//!     manifest: "//! name: Word count
//! //! icon: 🔢
//! //! about: Counts the words in a sentence
//! //! command: /count [sentence] - Count words
//! ",
//!     run: run,
//! }
//!
//! fn run(input: Invocation) -> Result<PluginOutput, String> {
//!     let PluginEvent::Command { args, .. } = input.event else {
//!         return Err("This plugin only has the command /count".into());
//!     };
//!     let count = args.split_whitespace().count();
//!     Ok(PluginOutput { whisper: Some(format!("{count} words")), ..Default::default() })
//! }
//! ```
//!
//! Build it with `cargo build --release --target wasm32-unknown-unknown` and upload the `.wasm` file under Plugins.
//! Plugins run in a sandbox: no files, no network, no clock. They can only ask for what is in [`host`], and only when
//! the person who installed them gave permission.

use hubbub_protocol::plugin::{HistoryItem, HostCall, Invocation, PluginOutput};
pub use hubbub_protocol::{card, plugin};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
pub use serde_json::{Value, json};

pub mod prelude {
    pub use crate::{Value, host, json};
    pub use hubbub_protocol::{
        card::{Block, Button, Card, Cell, CheckItem, Fact, Tone},
        lang::Lang,
        plugin::{Invocation, PluginEvent, PluginOutput},
    };
}

/// The result of a run, sent from the plugin to the server.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Ok(PluginOutput),
    Err(String),
}

/// What Hubbub can do for a plugin.
pub mod host {
    use super::*;

    /// Asks the AI of whoever installed the plugin. Needs the permission `ai`.
    pub fn ai(prompt: impl Into<String>) -> Result<String, String> {
        call(&HostCall::Ai { prompt: prompt.into() })
    }

    /// The latest messages, oldest first. Needs the permission `history`.
    pub fn history(limit: u32) -> Result<Vec<HistoryItem>, String> {
        call(&HostCall::History { limit })
    }

    /// Reads saved data. Needs the permission `storage`.
    pub fn load<T: DeserializeOwned>(key: &str) -> Result<Option<T>, String> {
        call(&HostCall::Load { key: key.to_owned() })
    }

    /// Saves data for later. Needs the permission `storage`.
    pub fn save(key: &str, value: impl Serialize) -> Result<(), String> {
        let value = serde_json::to_value(value).map_err(|e| e.to_string())?;
        call(&HostCall::Save { key: key.to_owned(), value })
    }

    /// Loads something from an `https://` address. Needs the permission `net:<domain>`.
    pub fn fetch(url: impl Into<String>) -> Result<Value, String> {
        call(&HostCall::Fetch { url: url.into() })
    }

    /// A note for debugging, shown in the plugin studio.
    pub fn log(text: impl Into<String>) {
        let _: Result<Value, _> = call(&HostCall::Log { text: text.into() });
    }

    fn call<T: DeserializeOwned>(request: &HostCall) -> Result<T, String> {
        serde_json::from_value(super::raw_call(request)?).map_err(|e| e.to_string())
    }
}

/// Sends a request to the server and waits for the answer.
#[cfg(target_arch = "wasm32")]
pub fn raw_call(request: &HostCall) -> Result<Value, String> {
    use hubbub_protocol::plugin::HostReply;

    #[link(wasm_import_module = "hubbub")]
    unsafe extern "C" {
        /// Returns the length of the waiting answer.
        fn call(ptr: *const u8, len: usize) -> usize;
        /// Copies the waiting answer to `ptr`.
        fn take(ptr: *mut u8);
    }

    let request = serde_json::to_vec(request).map_err(|e| e.to_string())?;
    // SAFETY: `request` outlives the call, and the server writes exactly `len` bytes into the memory that was just
    // allocated.
    let answer = unsafe {
        let len = call(request.as_ptr(), request.len());
        let mut buffer = vec![0u8; len];
        take(buffer.as_mut_ptr());
        buffer
    };
    match serde_json::from_slice(&answer).map_err(|e| e.to_string())? {
        HostReply::Ok(value) => Ok(value),
        HostReply::Err(message) => Err(message),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn raw_call(_: &HostCall) -> Result<Value, String> {
    Err("This only works while the plugin runs inside Hubbub".into())
}

/// The bridge between the plugin's memory and the server. Used through the macro [`plugin!`].
#[doc(hidden)]
pub mod glue {
    use super::*;

    pub fn alloc(len: usize) -> *mut u8 {
        Box::leak(vec![0u8; len].into_boxed_slice()).as_mut_ptr()
    }

    /// # Safety
    /// `ptr` must be `len` bytes of memory from [`alloc`].
    pub unsafe fn run(
        ptr: *mut u8,
        len: usize,
        handler: impl FnOnce(Invocation) -> Result<PluginOutput, String>,
    ) -> u64 {
        // SAFETY: this function's own condition.
        let input = unsafe { std::slice::from_raw_parts(ptr, len) };
        let reply = match serde_json::from_slice(input) {
            Ok(invocation) => match handler(invocation) {
                Ok(output) => Reply::Ok(output),
                Err(message) => Reply::Err(message),
            },
            Err(error) => Reply::Err(format!("The request could not be read: {error}")),
        };
        let bytes = serde_json::to_vec(&reply).unwrap_or_default().leak();
        ((bytes.as_ptr() as u64) << 32) | bytes.len() as u64
    }

    pub const fn bytes<const N: usize>(text: &str) -> [u8; N] {
        let source = text.as_bytes();
        let mut out = [0; N];
        let mut i = 0;
        while i < N {
            out[i] = source[i];
            i += 1;
        }
        out
    }
}

/// Declares a plugin: its introduction and the function that does the work.
#[macro_export]
macro_rules! plugin {
    (manifest: $manifest:expr, run: $handler:path $(,)?) => {
        #[used]
        #[cfg_attr(target_arch = "wasm32", unsafe(link_section = "hubbub"))]
        static HUBBUB_MANIFEST: [u8; $manifest.len()] = $crate::glue::bytes($manifest);

        #[unsafe(no_mangle)]
        pub extern "C" fn hubbub_alloc(len: usize) -> *mut u8 {
            $crate::glue::alloc(len)
        }

        /// # Safety
        /// Only the Hubbub server calls this function.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn hubbub_run(ptr: *mut u8, len: usize) -> u64 {
            // SAFETY: the server gets this memory from `hubbub_alloc(len)`.
            unsafe { $crate::glue::run(ptr, len, $handler) }
        }
    };
}
