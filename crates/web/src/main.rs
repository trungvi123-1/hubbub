//! The Hubbub app. It runs in the browser as WebAssembly.

// Inside `view!`, a `>` needs parentheses or it would end the tag.
#![allow(unused_parens)]

/// `t!` and `tn!` turn texts into the chosen language, see [`hubbub_protocol::lang`].
#[macro_use(t, tn)]
extern crate hubbub_protocol;

mod api;
mod calls;
mod dom;
mod kits;
mod motion;
mod outside;
mod prefs;
mod recorder;
mod route;
mod screens;
mod secret;
mod socket;
mod state;
mod time;
mod ui;
mod upload;

fn main() {
    console_error_panic_hook::set_once();
    prefs::load_lang();
    leptos::mount::mount_to_body(screens::Shell);
}
