//! One face for all AI providers.

use bytes::Bytes;
use hubbub_protocol::ai::{AiModel, AiProvider};
use tokio::sync::mpsc;

use super::{claude::Claude, compat::Compat};
use crate::{error::ApiResult, state::App};

/// A complete question for an AI.
#[derive(Default, Clone)]
pub struct Ask {
    pub system: String,
    /// Always starts with a turn of the person.
    pub turns: Vec<Turn>,
    pub effort: Effort,
    pub max_tokens: u32,
    /// Part of a long conversation, so caching it saves money.
    pub ongoing: bool,
}

#[derive(Clone)]
pub struct Turn {
    pub from_user: bool,
    pub text: String,
    /// A JPEG or WebP picture that comes along.
    pub images: Vec<Picture>,
}

#[derive(Clone)]
pub struct Picture {
    pub mime: String,
    pub bytes: Bytes,
}

impl Turn {
    pub fn user(text: impl Into<String>) -> Self {
        Self { from_user: true, text: text.into(), images: Vec::new() }
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self { from_user: false, text: text.into(), images: Vec::new() }
    }
}

/// How hard to think. Small jobs get quick, cheap answers.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Effort {
    Low,
    #[default]
    Medium,
    High,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Usage {
    pub input: i64,
    pub output: i64,
}

#[derive(Debug, Default)]
pub struct Answer {
    pub usage: Usage,
    /// The answer hit the length limit and was cut.
    pub cut_off: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AiError {
    BadKey,
    NoAccess,
    NoCredit,
    NoSuchModel,
    RateLimited,
    Overloaded,
    Refused,
    Timeout,
    Unreachable,
    Rejected(String),
}

impl AiError {
    /// For the person using the app: what happened and what to do about it.
    pub fn explain(&self) -> String {
        let text = match self {
            Self::BadKey => t!("The API key is wrong or was revoked. Replace it in Settings › AI"),
            Self::NoAccess => t!("This API key is not allowed to use the chosen model"),
            Self::NoCredit => {
                t!("Your AI account is out of credit. Top it up on the provider’s website and try again")
            }
            Self::NoSuchModel => t!("The provider does not have this model. Pick another one in Settings › AI"),
            Self::RateLimited => t!("Your API key is being used too fast. Wait a moment and try again"),
            Self::Overloaded => t!("The AI provider is overloaded. Try again in a few minutes"),
            Self::Refused => t!("The AI declined to answer this"),
            Self::Timeout => t!("The AI took too long and was stopped"),
            Self::Unreachable => t!("The AI provider cannot be reached"),
            Self::Rejected(reason) => return t!("The AI provider reported an error: {reason}", reason),
        };
        text.to_owned()
    }
}

pub enum Provider {
    Claude(Claude),
    Compat(Compat),
}

impl Provider {
    pub fn new(app: &App, kind: AiProvider, base_url: Option<&str>, key: &str) -> ApiResult<Self> {
        Ok(match kind {
            AiProvider::Anthropic => Self::Claude(Claude::new(key, app.config.anthropic_base_url.as_deref())?),
            AiProvider::OpenAiCompatible => {
                let base = app.outbound.check(base_url.unwrap_or_default())?;
                Self::Compat(Compat::new(app.outbound.client().clone(), base, key))
            }
        })
    }

    pub async fn models(&self) -> Result<Vec<AiModel>, AiError> {
        match self {
            Self::Claude(claude) => claude.models().await,
            Self::Compat(compat) => compat.models().await,
        }
    }

    /// Answers, pushing text into `out` as it arrives. Drop the future to cancel.
    pub async fn answer(&self, model: &str, ask: &Ask, out: mpsc::Sender<String>) -> Result<Answer, AiError> {
        match self {
            Self::Claude(claude) => claude.answer(model, ask, out).await,
            Self::Compat(compat) => compat.answer(model, ask, out).await,
        }
    }

    /// Answers in one go, for when nobody watches the text appear.
    pub async fn answer_whole(&self, model: &str, ask: &Ask) -> Result<(String, Answer), AiError> {
        let (tx, mut rx) = mpsc::channel::<String>(64);
        let collect = async {
            let mut text = String::new();
            while let Some(piece) = rx.recv().await {
                text.push_str(&piece);
            }
            text
        };
        let (answer, text) = tokio::join!(self.answer(model, ask, tx), collect);
        Ok((text, answer?))
    }
}
