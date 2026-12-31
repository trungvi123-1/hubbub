//! Compiles the plugin script runner to WebAssembly, to be built into the server.

use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    for path in [
        "crates/script-runner/src",
        "crates/script-runner/Cargo.toml",
        "crates/plugin-sdk/src",
        "crates/protocol/src",
        "Cargo.toml",
    ] {
        println!("cargo::rerun-if-changed={}", root.join(path).display());
    }
    println!("cargo::rerun-if-changed=migrations");

    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let target = out.join("guest");
    let status = Command::new(env::var("CARGO").unwrap())
        .args(["build", "--package", "hubbub-script-runner", "--profile", "guest"])
        .args(["--target", "wasm32-unknown-unknown"])
        .arg("--manifest-path")
        .arg(root.join("Cargo.toml"))
        // A folder of its own, because the outer cargo holds the lock on the main one.
        .arg("--target-dir")
        .arg(&target)
        // Flags for the server (or from clippy) do not apply to WebAssembly.
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTFLAGS")
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .status()
        .expect("cannot run cargo");
    assert!(status.success(), "cannot compile the plugin runner; run: rustup target add wasm32-unknown-unknown");
    fs::copy(
        target.join("wasm32-unknown-unknown/guest/hubbub_script_runner.wasm"),
        out.join("script-runner.wasm"),
    )
    .expect("cannot copy the plugin runner");
}
