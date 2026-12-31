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
    /// The suggested model. When empty, [`first_choice`] finds one in the list the service returns.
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
        id: "deepseek",
        name: "DeepSeek",
        provider: AiProvider::OpenAiCompatible,
        base_url: Some("https://api.deepseek.com"),
        key_page: "https://platform.deepseek.com/api_keys",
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

/// The model that a new connection starts with, so that connecting takes a single press. People can pick another one
/// afterwards. Services also list models that cannot chat, and the biggest ones cost the most: this takes the newest of the
/// quick ones.
pub fn first_choice(models: &[AiModel]) -> Option<&AiModel> {
    const NO_CHAT: &[&str] = &[
        "embed",
        "whisper",
        "tts",
        "transcri",
        "audio",
        "speech",
        "realtime",
        "live",
        "image",
        "dall-e",
        "veo",
        "sora",
        "moderation",
        "guard",
        "rerank",
        "search",
        "codex",
        "babbage",
        "davinci",
        "robotics",
        "computer",
        "bge",
    ];
    const QUICK: &[&str] = &["flash", "mini", "haiku", "instant", "small"];
    const ODD: &[&str] = &["preview", "exp", "beta", "lite", "nano", "latest", "free"];

    let words = |id: &str| -> Vec<String> {
        id.to_lowercase().split(|c: char| !c.is_alphanumeric()).map(str::to_owned).collect()
    };
    let score = |model: &AiModel| {
        let id = model.id.to_lowercase();
        let words = words(&id);
        let has = |list: &[&str]| list.iter().any(|w| words.iter().any(|x| x == w));
        // Dates such as 2026-05-01 or 0914 are no version numbers.
        let version: Vec<u32> = id
            .split(|c: char| !c.is_ascii_digit())
            .filter(|n| (1..=2).contains(&n.len()))
            .filter_map(|n| n.parse().ok())
            .collect();
        let dated = id.split(|c: char| !c.is_ascii_digit()).any(|n| n.len() > 3);
        (
            !NO_CHAT.iter().any(|w| id.contains(w)),
            has(QUICK),
            !has(ODD) && !dated,
            version,
            std::cmp::Reverse(id.len()),
        )
    };
    models.iter().max_by_key(|model| score(model))
}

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

#[cfg(test)]
mod tests {
    use super::*;

    fn first(ids: &[&str]) -> String {
        let models: Vec<AiModel> =
            ids.iter().map(|id| AiModel { id: (*id).into(), name: String::new() }).collect();
        first_choice(&models).map(|m| m.id.clone()).unwrap_or_default()
    }

    #[test]
    fn a_connection_starts_with_a_quick_new_model() {
        assert_eq!(first(&["deepseek-flash", "deepseek-pro"]), "deepseek-flash");
        assert_eq!(
            first(&[
                "babbage-002",
                "gpt-4o-mini",
                "gpt-5",
                "gpt-5-mini",
                "gpt-5.4-mini",
                "gpt-5.4-mini-2026-03-05"
            ]),
            "gpt-5.4-mini"
        );
        assert_eq!(
            first(&[
                "models/gemini-2.5-flash",
                "models/gemini-3.5-flash",
                "models/gemini-3.5-flash-lite",
                "models/gemini-4-pro"
            ]),
            "models/gemini-3.5-flash"
        );
        assert_eq!(
            first(&["gemini-3-flash-preview", "gemini-2.5-flash"]),
            "gemini-2.5-flash",
            "nothing that is not finished"
        );
    }

    #[test]
    fn a_connection_never_starts_with_a_model_that_cannot_chat() {
        assert_eq!(
            first(&["gpt-5-mini-tts", "gpt-image-2-mini", "text-embedding-3-small", "whisper-1", "gpt-5"]),
            "gpt-5"
        );
        assert_eq!(first(&["bge-small-en-v1.5", "qwen3-8b-instruct"]), "qwen3-8b-instruct");
        assert_eq!(first(&["only-this-one"]), "only-this-one");
        assert_eq!(first(&[]), "", "the person is asked for a name");
    }
}
