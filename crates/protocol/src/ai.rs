//! Personal AI: everyone connects their own with their own API key.

use serde::{Deserialize, Serialize};

use crate::{ChatId, MessageId, Millis, Uuid, t, user::UserBrief};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AiProvider {
    /// Claude, through Anthropic's official SDK.
    Anthropic,
    /// Anything that speaks `chat/completions`: OpenAI, Gemini, Groq, OpenRouter, Ollama…
    OpenAiCompatible,
}

impl AiProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenAiCompatible => "openai_compatible",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "anthropic" => Self::Anthropic,
            "openai_compatible" => Self::OpenAiCompatible,
            _ => return None,
        })
    }
}

/// Services set up in advance, so people only paste a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AiPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub provider: AiProvider,
    /// `None` for Claude: the SDK knows the address.
    pub base_url: Option<&'static str>,
    /// Where to get an API key.
    pub key_page: &'static str,
    /// The suggested model. When empty, people pick from the list the service returns.
    pub model: &'static str,
}

impl AiPreset {
    pub fn title(&self) -> &'static str {
        if self.id == "custom" { t!("Another server") } else { self.name }
    }
}

pub const PRESETS: &[AiPreset] = &[
    AiPreset {
        id: "claude",
        name: "Claude",
        provider: AiProvider::Anthropic,
        base_url: None,
        key_page: "https://platform.claude.com/settings/keys",
        model: "claude-opus-5-6",
    },
    AiPreset {
        id: "openai",
        name: "OpenAI",
        provider: AiProvider::OpenAiCompatible,
        base_url: Some("https://api.openai.com/v1"),
        key_page: "https://platform.openai.com/api-keys",
        model: "",
    },
    AiPreset {
        id: "gemini",
        name: "Google Gemini",
        provider: AiProvider::OpenAiCompatible,
        base_url: Some("https://generativelanguage.googleapis.com/v1beta/openai"),
        key_page: "https://aistudio.google.com/apikey",
        model: "",
    },
    AiPreset {
        id: "groq",
        name: "Groq",
        provider: AiProvider::OpenAiCompatible,
        base_url: Some("https://api.groq.com/openai/v1"),
        key_page: "https://console.groq.com/keys",
        model: "",
    },
    AiPreset {
        id: "openrouter",
        name: "OpenRouter",
        provider: AiProvider::OpenAiCompatible,
        base_url: Some("https://openrouter.ai/api/v1"),
        key_page: "https://openrouter.ai/settings/keys",
        model: "",
    },
    AiPreset {
        id: "custom",
        name: "Another server",
        provider: AiProvider::OpenAiCompatible,
        base_url: Some(""),
        key_page: "",
        model: "",
    },
];

/// A connected AI. The API key never comes back to the app, only its last few characters.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiConnection {
    pub id: Uuid,
    pub provider: AiProvider,
    pub label: String,
    pub base_url: Option<String>,
    pub key_hint: String,
    pub model: String,
    pub is_default: bool,
    pub created_at: Millis,
    pub last_used_at: Option<Millis>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SaveAiConnection {
    pub provider: AiProvider,
    pub label: String,
    pub base_url: Option<String>,
    pub api_key: String,
    pub model: String,
}

/// Asks the service whether a key works and which models it has.
#[derive(Clone, Serialize, Deserialize)]
pub struct ProbeAi {
    pub provider: AiProvider,
    pub base_url: Option<String>,
    pub api_key: String,
}

// API keys must never reach a log, even when someone prints the whole struct while debugging.
impl std::fmt::Debug for SaveAiConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SaveAiConnection")
            .field("provider", &self.provider)
            .field("base_url", &self.base_url)
            .field("api_key", &"***")
            .field("model", &self.model)
            .finish()
    }
}

impl std::fmt::Debug for ProbeAi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProbeAi")
            .field("provider", &self.provider)
            .field("base_url", &self.base_url)
            .field("api_key", &"***")
            .finish()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateAiConnection {
    pub label: Option<String>,
    pub model: Option<String>,
    #[serde(default)]
    pub make_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiModel {
    pub id: String,
    pub name: String,
}

/// How I want my AI to behave.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiPrefs {
    pub instructions: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiUsage {
    pub model: String,
    pub runs: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RewriteStyle {
    Fix,
    Shorter,
    Polite,
    Friendly,
}

impl RewriteStyle {
    pub const ALL: [Self; 4] = [Self::Fix, Self::Shorter, Self::Polite, Self::Friendly];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fix => t!("Fix the spelling"),
            Self::Shorter => t!("Make it shorter"),
            Self::Polite => t!("More polite"),
            Self::Friendly => t!("Friendlier"),
        }
    }
}

/// Languages a draft can be translated into: code, own name, English name. The AI knows more languages than the
/// app does, so this list is longer than [`crate::lang::Lang`].
pub const TONGUES: &[(&str, &str, &str)] = &[
    ("en", "English", "English"),
    ("vi", "Tiếng Việt", "Vietnamese"),
    ("es", "Español", "Spanish"),
    ("fr", "Français", "French"),
    ("de", "Deutsch", "German"),
    ("pt", "Português", "Portuguese"),
    ("ja", "日本語", "Japanese"),
    ("ko", "한국어", "Korean"),
    ("zh", "中文", "Chinese"),
];

/// The English name of a language in [`TONGUES`].
pub fn tongue(code: &str) -> Option<&'static str> {
    TONGUES.iter().find(|(c, ..)| *c == code).map(|(.., english)| *english)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiTurn {
    pub from_me: bool,
    pub text: String,
}

/// A job for the AI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum AiTask {
    /// A private question about the chat. Nobody else sees it.
    Ask {
        question: String,
        #[serde(default)]
        history: Vec<AiTurn>,
        #[serde(default)]
        thread_root: Option<MessageId>,
    },
    /// Sums up what I have not read, after message number `since`.
    CatchUp {
        #[serde(default)]
        since: Option<i64>,
    },
    /// Suggests a few replies.
    Suggest,
    Rewrite {
        text: String,
        style: RewriteStyle,
    },
    /// Translates a draft before it is sent. `to` is a code from [`TONGUES`].
    TranslateDraft {
        text: String,
        to: String,
    },
    /// Translates a message for me. `to` is a code from [`TONGUES`].
    Translate {
        message_id: MessageId,
        to: String,
    },
    /// Answers right in the chat, for everyone to see (`/ai`).
    Public {
        prompt: String,
        #[serde(default)]
        thread_root: Option<MessageId>,
    },
    /// Writes or changes a plugin from a description.
    WritePlugin {
        request: String,
        #[serde(default)]
        source: Option<String>,
        #[serde(default)]
        error: Option<String>,
    },
    /// Writes or changes the page of a [`Widget`](crate::widget::Widget) from a description.
    WriteWidget {
        request: String,
        #[serde(default)]
        source: Option<String>,
        #[serde(default)]
        error: Option<String>,
        /// The message the widget answers. Its chat has to let AI read along.
        #[serde(default)]
        message: Option<String>,
    },
    /// A widget asks something for the person who pressed it.
    Answer {
        prompt: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartAi {
    #[serde(default)]
    pub chat_id: Option<ChatId>,
    pub task: AiTask,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiStarted {
    pub run_id: Uuid,
    pub model: String,
}

/// Progress of an AI run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AiFrame {
    pub run_id: Uuid,
    #[serde(default)]
    pub chat_id: Option<ChatId>,
    #[serde(default)]
    pub thread_root: Option<MessageId>,
    /// Set when the whole chat watches this person's AI answer.
    #[serde(default)]
    pub public_by: Option<UserBrief>,
    pub step: AiStep,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum AiStep {
    Started {
        model: String,
    },
    Delta {
        text: String,
    },
    /// `text` is the whole answer, so missing a few pieces on the way does no harm.
    Done {
        text: String,
    },
    /// `message` is for the person who asked. Others who watch get an empty one.
    Failed {
        message: String,
    },
}
