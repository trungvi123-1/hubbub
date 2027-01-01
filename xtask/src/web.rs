//! Packs the web app: Rust → WebAssembly → `dist/`, ready for the server to embed.

use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::Stdio,
    time::Instant,
};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use wasm_bindgen_cli_support::Bindgen;

use crate::{cargo, root};

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    /// Compiles fast, for trying things out.
    Fast,
    /// As small as possible, for releases.
    Small,
}

/// Copied as they are, because their names have to stay the same.
const FIXED: &[&str] = &[
    "icon.svg",
    "icon-192.png",
    "icon-512.png",
    "icon-maskable.png",
    "apple-touch-icon.png",
    "badge.png",
    "app.webmanifest",
    "sw.js",
];

/// The CSS files are joined in this order.
const STYLES: &[&str] = &[
    "tokens.css",
    "base.css",
    "controls.css",
    "shell.css",
    "space.css",
    "bots.css",
    "conversation.css",
    "composer.css",
    "call.css",
    "secret.css",
    "panel.css",
    "pages.css",
    "auth.css",
    "motion.css",
];

pub fn build(mode: Mode) -> Result<()> {
    let started = Instant::now();
    let wasm = compile(mode)?;

    let root = root();
    let (web, dist) = (root.join("crates/web"), root.join("dist"));
    if dist.exists() {
        fs::remove_dir_all(&dist)?;
    }
    fs::create_dir_all(dist.join("assets"))?;

    let work = root.join("dist/.tmp");
    Bindgen::new()
        .input_path(&wasm)
        .web(true)?
        .typescript(false)
        .remove_name_section(mode == Mode::Small)
        .remove_producers_section(true)
        .out_name("hubbub")
        .generate(&work)?;
    let script = fs::read(work.join("hubbub.js"))?;
    let module = fs::read(work.join("hubbub_bg.wasm"))?;
    fs::remove_dir_all(&work)?;

    let mut css = String::new();
    for name in STYLES {
        let path = web.join("style").join(name);
        css += &fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
        css.push('\n');
    }

    // File names carry a hash of the content. New content means a new name, so browsers can keep files forever.
    let mut assets = Assets { dir: dist.join("assets"), squeeze: mode == Mode::Small, total: 0 };
    let css = assets.add("hubbub", "css", css.as_bytes())?;
    let theme = assets.add("theme", "js", &fs::read(web.join("static/theme.js"))?)?;
    let studio = assets.add("studio", "js", &fs::read(web.join("static/studio.js"))?)?;
    let sound = assets.add("sound", "js", &fs::read(web.join("static/sound.js"))?)?;
    let module = assets.add("hubbub", "wasm", &module)?;
    let script = assets.add("hubbub", "js", &script)?;
    let boot = format!(
        "import init from \"./{script}\";\ninit({{ module_or_path: new URL(\"./{module}\", import.meta.url) }});\n"
    );
    let boot = assets.add("boot", "js", boot.as_bytes())?;

    let mut page = fs::read_to_string(web.join("index.html"))?;
    for (key, value) in [
        ("{{css}}", &css),
        ("{{theme}}", &theme),
        ("{{studio}}", &studio),
        ("{{sound}}", &sound),
        ("{{script}}", &script),
        ("{{module}}", &module),
        ("{{boot}}", &boot),
    ] {
        if !page.contains(key) {
            bail!("index.html has no {key}");
        }
        page = page.replace(key, value);
    }
    fs::write(dist.join("index.html"), &page)?;
    for name in FIXED {
        fs::copy(web.join("static").join(name), dist.join(name)).with_context(|| format!("{name} is missing"))?;
    }

    println!(
        "Packed the web app into {} in {:.1} s ({} KB to download)",
        dist.display(),
        started.elapsed().as_secs_f32(),
        assets.total / 1024
    );
    Ok(())
}

/// Compiles the web crate and returns the path of its `.wasm` file.
fn compile(mode: Mode) -> Result<PathBuf> {
    let profile = match mode {
        Mode::Fast => "web-dev",
        Mode::Small => "web",
    };
    let output = cargo()
        .args(["build", "-p", "hubbub-web", "--target", "wasm32-unknown-unknown", "--profile", profile])
        .arg("--message-format=json-render-diagnostics")
        .stderr(Stdio::inherit())
        .output()
        .context("cannot run cargo")?;
    if !output.status.success() {
        bail!("the web app does not compile");
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == "hubbub-web")
        .find_map(|m| {
            let files = m["filenames"].as_array()?;
            files.iter().filter_map(|f| f.as_str()).find(|f| f.ends_with(".wasm")).map(PathBuf::from)
        })
        .context("the compiled .wasm file is nowhere to be found")
}

struct Assets {
    dir: PathBuf,
    squeeze: bool,
    total: usize,
}

impl Assets {
    fn add(&mut self, name: &str, extension: &str, content: &[u8]) -> Result<String> {
        let hash: String = Sha256::digest(content).iter().take(6).map(|b| format!("{b:02x}")).collect();
        let file = format!("{name}-{hash}.{extension}");
        let path = self.dir.join(&file);
        fs::write(&path, content)?;
        self.total += if self.squeeze { compress(&path, content)? } else { content.len() };
        Ok(file)
    }
}

/// Compressed once while packing, so the server only has to send it.
fn compress(path: &Path, content: &[u8]) -> Result<usize> {
    let mut packed = Vec::new();
    let mut writer = brotli::CompressorWriter::new(&mut packed, 64 * 1024, 11, 22);
    writer.write_all(content)?;
    drop(writer);
    let mut name = path.as_os_str().to_owned();
    name.push(".br");
    fs::write(name, &packed)?;
    Ok(packed.len())
}
