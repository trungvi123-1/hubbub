//! Configuration, read from environment variables. `.env.example` explains every one of them.

use std::{
    env, fs,
    io::ErrorKind,
    net::SocketAddr,
    path::{Path, PathBuf},
    str::FromStr,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use base64::prelude::*;
use serde::Deserialize;
use url::Url;

#[derive(Clone)]
pub struct Config {
    pub database_url: String,
    pub listen: SocketAddr,
    /// The address people type into their browser.
    pub public_url: Url,
    pub data_dir: PathBuf,
    pub master_key: Option<[u8; 32]>,
    pub signup_open: bool,
    /// Behind a trusted proxy, take the real IP address from `X-Forwarded-For`.
    pub trust_proxy: bool,
    /// Lets people sign in with Google.
    pub google: Option<GoogleConfig>,
    pub s3: Option<S3Config>,
    /// The largest file people can send, in bytes.
    pub max_file: i64,
    pub calls: CallsConfig,
    /// Let AI and plugins reach private addresses (Ollama on the same machine). Never on a server where strangers
    /// can sign up: they could use it to look around your network.
    pub allow_private_network: bool,
    /// Another address for the Claude API, for tests or a gateway.
    pub anthropic_base_url: Option<String>,
    /// How long people get to read a message before their closed browsers hear about it.
    pub push_after: Duration,
    /// Turns rate limits off. For tests only.
    pub unlimited: bool,
}

#[derive(Clone)]
pub struct S3Config {
    pub bucket: String,
    pub region: String,
    /// Empty for Amazon S3. Set it for R2, B2, MinIO…
    pub endpoint: Option<String>,
    pub access_key: String,
    pub secret_key: String,
    /// Devices upload to and download from the bucket through signed links, not through the server.
    pub direct: bool,
}

/// How devices find a way to each other for calls.
#[derive(Clone, Default)]
pub struct CallsConfig {
    /// Servers that tell a device its own address on the internet.
    pub stun: Vec<String>,
    /// Relays for devices that cannot reach each other at all.
    pub turn: Vec<String>,
    /// Shared with the relays, to make passwords for them.
    pub turn_secret: String,
    /// Never connect devices directly, so that nobody learns the address of anybody else.
    pub relay_only: bool,
    /// Devices that find no other way send their sound and pictures through this server.
    pub through_server: bool,
}

/// Who we are for Google. It gives this out under "Clients" in its console.
#[derive(Clone)]
pub struct GoogleConfig {
    pub client_id: String,
    pub client_secret: String,
    /// Where people say yes.
    pub auth_url: Url,
    /// Where we ask who it was.
    pub token_url: Url,
    /// Where Google may send people back to, if we know it.
    pub returns: Vec<String>,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let listen: SocketAddr = parse("HUBBUB_LISTEN", "127.0.0.1:8080")?;
        let public_url: Url = parse("HUBBUB_PUBLIC_URL", &format!("http://localhost:{}", listen.port()))?;
        if !matches!(public_url.scheme(), "http" | "https") || public_url.host().is_none() {
            bail!("HUBBUB_PUBLIC_URL must look like https://chat.example.com");
        }

        let data_dir: PathBuf = var("HUBBUB_DATA_DIR").unwrap_or_else(|| "data".into()).into();
        Ok(Self {
            database_url: var("DATABASE_URL")
                .context("DATABASE_URL is missing, for example postgres://hubbub:password@localhost/hubbub")?,
            listen,
            public_url,
            google: GoogleConfig::load(&data_dir)?,
            data_dir,
            master_key: var("HUBBUB_MASTER_KEY").map(|k| decode_master_key(&k)).transpose()?,
            signup_open: flag("HUBBUB_SIGNUP_OPEN", true)?,
            trust_proxy: flag("HUBBUB_TRUST_PROXY", false)?,
            s3: S3Config::from_env()?,
            calls: CallsConfig::from_env()?,
            max_file: parse::<i64>("HUBBUB_MAX_FILE_MB", "2048")?.clamp(1, 1 << 20) * 1024 * 1024,
            allow_private_network: flag("HUBBUB_ALLOW_PRIVATE_NETWORK", false)?,
            anthropic_base_url: var("HUBBUB_ANTHROPIC_BASE_URL"),
            push_after: Duration::from_secs(2),
            unlimited: false,
        })
    }

    pub fn is_https(&self) -> bool {
        self.public_url.scheme() == "https"
    }
}

impl GoogleConfig {
    /// From two variables, or from the file that Google offers for download, saved as `google.json` in the data folder.
    fn load(data_dir: &Path) -> Result<Option<Self>> {
        if let Some(client_id) = var("HUBBUB_GOOGLE_CLIENT_ID") {
            return Ok(Some(Self {
                client_id,
                client_secret: var("HUBBUB_GOOGLE_CLIENT_SECRET")
                    .context("HUBBUB_GOOGLE_CLIENT_ID is set, so HUBBUB_GOOGLE_CLIENT_SECRET is needed too")?,
                auth_url: "https://accounts.google.com/o/oauth2/v2/auth".parse()?,
                token_url: "https://oauth2.googleapis.com/token".parse()?,
                returns: Vec::new(),
            }));
        }
        let path = data_dir.join("google.json");
        match fs::read_to_string(&path) {
            Ok(text) => Self::read(&text).with_context(|| format!("{} cannot be used", path.display())).map(Some),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    fn read(text: &str) -> Result<Self> {
        #[derive(Deserialize)]
        struct File {
            web: Option<Web>,
        }
        #[derive(Deserialize)]
        struct Web {
            client_id: String,
            client_secret: String,
            auth_uri: String,
            token_uri: String,
            #[serde(default)]
            redirect_uris: Vec<String>,
        }

        // Some editors put an invisible mark in front.
        let file: File = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .context("this is not the file that Google offers when a client is created")?;
        let web = file.web.context("the client at Google has to be of the type “Web application”")?;
        let token_url: Url = web.token_uri.parse()?;
        // It gets our secret, and we believe what it says.
        let is_here = token_url.host_str().is_some_and(|host| matches!(host, "localhost" | "127.0.0.1"));
        if token_url.scheme() != "https" && !is_here {
            bail!("its token_uri has to start with https://");
        }
        Ok(Self {
            client_id: web.client_id,
            client_secret: web.client_secret,
            auth_url: web.auth_uri.parse()?,
            token_url,
            returns: web.redirect_uris,
        })
    }
}

impl S3Config {
    fn from_env() -> Result<Option<Self>> {
        let Some(bucket) = var("HUBBUB_S3_BUCKET") else { return Ok(None) };
        let need =
            |name: &str| var(name).with_context(|| format!("HUBBUB_S3_BUCKET is set, so {name} is needed too"));
        Ok(Some(Self {
            bucket,
            region: var("HUBBUB_S3_REGION").unwrap_or_else(|| "auto".into()),
            endpoint: var("HUBBUB_S3_ENDPOINT"),
            access_key: need("HUBBUB_S3_ACCESS_KEY")?,
            secret_key: need("HUBBUB_S3_SECRET_KEY")?,
            direct: flag("HUBBUB_S3_DIRECT", false)?,
        }))
    }
}

impl CallsConfig {
    fn from_env() -> Result<Self> {
        let list = |name: &str, default: &str| -> Vec<String> {
            let text = var(name).unwrap_or_else(|| default.to_owned());
            text.split(',')
                .map(|part| part.trim().to_owned())
                .filter(|part| !part.is_empty() && part != "none")
                .collect()
        };
        let calls = Self {
            stun: list("HUBBUB_STUN", "stun:stun.cloudflare.com:3478"),
            turn: list("HUBBUB_TURN", ""),
            turn_secret: var("HUBBUB_TURN_SECRET").unwrap_or_default(),
            relay_only: flag("HUBBUB_CALLS_RELAY_ONLY", false)?,
            through_server: flag("HUBBUB_CALLS_THROUGH_SERVER", true)?,
        };
        if !calls.turn.is_empty() && calls.turn_secret.is_empty() {
            bail!("HUBBUB_TURN is set, so HUBBUB_TURN_SECRET is needed too");
        }
        if calls.relay_only && calls.turn.is_empty() && !calls.through_server {
            bail!("HUBBUB_CALLS_RELAY_ONLY needs a relay in HUBBUB_TURN, or HUBBUB_CALLS_THROUGH_SERVER");
        }
        Ok(calls)
    }
}

pub fn decode_master_key(text: &str) -> Result<[u8; 32]> {
    let bytes = BASE64_STANDARD.decode(text.trim()).context("the master key must be base64")?;
    match <[u8; 32]>::try_from(bytes) {
        Ok(key) => Ok(key),
        Err(bytes) => bail!("the master key must be exactly 32 bytes long, this one has {}", bytes.len()),
    }
}

fn var(name: &str) -> Option<String> {
    env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn parse<T: FromStr>(name: &str, default: &str) -> Result<T>
where
    T::Err: std::error::Error + Send + Sync + 'static,
{
    let text = var(name).unwrap_or_else(|| default.to_owned());
    text.parse().with_context(|| format!("{name}={text} is not valid"))
}

fn flag(name: &str, default: bool) -> Result<bool> {
    match var(name).as_deref() {
        None => Ok(default),
        Some("1" | "true" | "yes" | "on") => Ok(true),
        Some("0" | "false" | "no" | "off") => Ok(false),
        Some(other) => bail!("{name} must be true or false, not {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_file_from_google_as_it_is() {
        let file = |kind: &str, token: &str| {
            format!(
                r#"{{"{kind}":{{"client_id":"7.apps.googleusercontent.com","project_id":"p","auth_uri":"https://accounts.google.com/o/oauth2/auth","token_uri":"{token}","client_secret":"s","redirect_uris":["https://chat.example.com/x"]}}}}"#
            )
        };
        let google =
            GoogleConfig::read(&format!("\u{feff}{}", file("web", "https://oauth2.googleapis.com/token")))
                .unwrap();
        assert_eq!((google.client_id.as_str(), google.returns.len()), ("7.apps.googleusercontent.com", 1));
        assert!(
            GoogleConfig::read(&file("installed", "https://oauth2.googleapis.com/token")).is_err(),
            "a desktop app"
        );
        assert!(GoogleConfig::read(&file("web", "http://example.com/token")).is_err());
        assert!(GoogleConfig::read("{}").is_err() && GoogleConfig::read("").is_err());

        let folder = tempfile::tempdir().unwrap();
        assert!(GoogleConfig::load(folder.path()).unwrap().is_none(), "nothing there is fine");
        fs::write(folder.path().join("google.json"), "oops").unwrap();
        assert!(GoogleConfig::load(folder.path()).is_err(), "something broken is not");
    }
}
