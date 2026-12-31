//! Runs and tests Hubbub on a developer's computer. PostgreSQL does not have to be installed.

use std::{env, fs, path::PathBuf, process::Command, time::Duration};

use anyhow::{Context, Result, bail};
use postgresql_embedded::{PostgreSQL, Settings};
use tokio::runtime::Runtime;

use crate::{cargo, root, run as execute, web};

/// The database for one run: from the environment if it is set, otherwise started here.
struct Database {
    url: String,
    /// Held so that PostgreSQL stops together with this command.
    _server: Option<PostgreSQL>,
}

impl Database {
    /// `keep` is where the data stays for the next time. Without it, everything is deleted afterwards.
    async fn start(variable: &str, keep: Option<PathBuf>) -> Result<Self> {
        if let Ok(url) = env::var(variable) {
            println!("Using the PostgreSQL in {variable}");
            return Ok(Self { url, _server: None });
        }
        let mut settings = Settings::new();
        settings.timeout = Some(Duration::from_secs(120));
        // Every test is a server with its own pool of connections.
        settings.configuration.insert("max_connections".into(), "300".into());
        if let Some(dir) = env::var_os("HUBBUB_POSTGRES_DIR") {
            settings.installation_dir = dir.into();
            settings.trust_installation_dir = true;
        }
        if let Some(dir) = keep {
            fs::create_dir_all(&dir)?;
            settings.data_dir = dir.join("postgres");
            settings.password = "hubbub".into();
            settings.temporary = false;
        } else {
            // Every test creates a database of its own, and nobody misses them after a power cut.
            for safety in ["fsync", "synchronous_commit", "full_page_writes"] {
                settings.configuration.insert(safety.into(), "off".into());
            }
        }

        println!("Starting PostgreSQL (the first time downloads a few dozen MB)");
        let mut server = PostgreSQL::new(settings);
        server.setup().await.context(
            "cannot set up PostgreSQL. If it is installed already, set HUBBUB_POSTGRES_DIR (the folder with bin/), \
             or put the address of a running one into DATABASE_URL",
        )?;
        server.start().await.context("PostgreSQL does not start")?;
        if !server.database_exists("hubbub").await? {
            server.create_database("hubbub").await?;
        }
        Ok(Self { url: server.settings().url("hubbub"), _server: Some(server) })
    }
}

fn runtime() -> Result<Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?)
}

/// Defaults for development, unless you have set the variable yourself.
fn default_env(command: &mut Command, name: &str, value: impl AsRef<std::ffi::OsStr>) {
    if env::var_os(name).is_none() {
        command.env(name, value);
    }
}

pub fn run(keep_web: bool) -> Result<()> {
    if !keep_web || !root().join("dist/index.html").exists() {
        web::build(web::Mode::Fast)?;
    }
    // Compile first, so mistakes show up before waiting for the database.
    execute(cargo().args(["build", "--package", "hubbub-server"]))?;

    let home = root().join("data").join("dev");
    runtime()?.block_on(async {
        let database = Database::start("DATABASE_URL", Some(home.clone())).await?;
        let mut command = cargo();
        command.args(["run", "--quiet", "--package", "hubbub-server"]).env("DATABASE_URL", &database.url);
        default_env(&mut command, "HUBBUB_DATA_DIR", &home);
        // To connect Ollama or the pretend AI running on this same computer.
        default_env(&mut command, "HUBBUB_ALLOW_PRIVATE_NETWORK", "true");

        let mut server = tokio::process::Command::from(command).spawn().context("cannot run hubbub-server")?;
        let status = tokio::select! {
            status = server.wait() => status?,
            // Ctrl+C reaches both. Let the server finish before the database stops.
            _ = tokio::signal::ctrl_c() => {
                server.wait().await?;
                return Ok(());
            }
        };
        if !status.success() {
            bail!("hubbub-server stopped with an error ({status})");
        }
        Ok(())
    })
}

pub fn test() -> Result<()> {
    runtime()?.block_on(async {
        let database = Database::start("TEST_DATABASE_URL", None).await?;
        execute(cargo().args(["test", "--workspace"]).env("TEST_DATABASE_URL", &database.url))
    })
}
