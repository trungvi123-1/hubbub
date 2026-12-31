//! `cargo xtask <job>`: chores for working on Hubbub.

mod dev;
mod web;

use std::{
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use anyhow::{Context, Result, bail};

const HELP: &str = "\
cargo xtask web [--fast]   Packs the web app into dist/ (--fast: skips optimizing, for trying things out)
cargo xtask dev [--keep]   Runs Hubbub on this computer, PostgreSQL included (--keep: uses dist/ as it is)
cargo xtask test           Runs all tests, PostgreSQL included";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let result = match args.first().map(String::as_str) {
        Some("web") => web::build(if has("--fast") { web::Mode::Fast } else { web::Mode::Small }),
        Some("dev") => dev::run(has("--keep")),
        Some("test") => dev::test(),
        _ => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("xtask is part of the project").to_owned()
}

fn cargo() -> Command {
    let mut command = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    command.current_dir(root());
    command
}

fn run(command: &mut Command) -> Result<()> {
    let status = command.status().with_context(|| format!("cannot run {command:?}"))?;
    if !status.success() {
        bail!("{command:?} failed ({status})");
    }
    Ok(())
}
