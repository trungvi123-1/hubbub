//! Claude, through Anthropic's official SDK.

use std::time::Duration;

use anthropic::{
    ApiErrorKind, CallError, Client, StreamError,
    types::{
        beta::messages::{
            BetaBase64ImageSourceMediaType, BetaCacheControl, BetaContentBlockParam, BetaEffortLevel,
            BetaFallbacksParam, BetaImageBlockParam, BetaMessageParam, BetaOutputConfig, BetaStopReason,
            MessageCreateParams,
        },
        models::ModelListParams,
    },
};
use hubbub_protocol::ai::AiModel;
use tokio::sync::mpsc;

use super::provider::{AiError, Answer, Ask, Effort, Turn, Usage};
use crate::error::ApiResult;

pub struct Claude {
    client: Client,
}

impl Claude {
    /// `Client::builder()` does not read environment variables, so this person's key never mixes with anyone else's or
    /// the server's.
    pub fn new(key: &str, base_url: Option<&str>) -> ApiResult<Self> {
        let mut builder = Client::builder()
            .api_key(key)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(600));
        if let Some(url) = base_url {
            builder = builder.base_url(url);
        }
        Ok(Self { client: builder.build().map_err(anyhow::Error::from)? })
    }

    pub async fn models(&self) -> Result<Vec<AiModel>, AiError> {
        let page = self.client.models().list(ModelListParams::new().limit(100)).await.map_err(from_call)?;
        Ok(page.data.into_iter().map(|m| AiModel { id: m.id, name: m.display_name }).collect())
    }

    pub async fn answer(&self, model: &str, ask: &Ask, out: mpsc::Sender<String>) -> Result<Answer, AiError> {
        let mut params = MessageCreateParams::new(model, ask.turns.iter().map(message), i64::from(ask.max_tokens))
            .system(ask.system.as_str());
        if takes_effort(model) {
            params = params.output_config(BetaOutputConfig::new().effort(match ask.effort {
                Effort::Low => BetaEffortLevel::Low,
                Effort::Medium => BetaEffortLevel::Medium,
                Effort::High => BetaEffortLevel::High,
            }));
        }
        if ask.ongoing {
            params = params.cache_control(BetaCacheControl::ephemeral());
        }
        if has_fallback(model) {
            // Safety classifiers sometimes stop an ordinary question. Anthropic then hands it to another model by
            // itself, and nobody has to ask again.
            params = params.add_beta("server-side-fallback-2026-07-01").fallbacks(BetaFallbacksParam::Default);
        }

        let mut stream =
            self.client.beta().messages().create_stream(params).accumulate().await.map_err(from_call)?;
        while let Some(event) = stream.try_next().await.map_err(from_stream)? {
            if let Some(text) = event.text_delta()
                && out.send(text.to_owned()).await.is_err()
            {
                break;
            }
        }
        let message = stream.final_message().await.map_err(from_stream)?;
        if message.stop_reason == Some(BetaStopReason::Refusal) {
            return Err(AiError::Refused);
        }
        let usage = &message.usage;
        Ok(Answer {
            usage: Usage {
                input: usage.input_tokens
                    + usage.cache_creation_input_tokens.unwrap_or_default()
                    + usage.cache_read_input_tokens.unwrap_or_default(),
                output: usage.output_tokens,
            },
            cut_off: message.stop_reason == Some(BetaStopReason::MaxTokens),
        })
    }
}

fn message(turn: &Turn) -> BetaMessageParam {
    if !turn.from_user {
        return BetaMessageParam::assistant(turn.text.as_str());
    }
    let mut content: Vec<BetaContentBlockParam> = turn
        .images
        .iter()
        .filter_map(|picture| {
            let kind = match picture.mime.as_str() {
                "image/jpeg" => BetaBase64ImageSourceMediaType::Jpeg,
                "image/png" => BetaBase64ImageSourceMediaType::Png,
                "image/webp" => BetaBase64ImageSourceMediaType::WebP,
                "image/gif" => BetaBase64ImageSourceMediaType::Gif,
                _ => return None,
            };
            Some(BetaImageBlockParam::from_bytes(&picture.bytes, kind).into())
        })
        .collect();
    if !turn.text.is_empty() {
        content.push(BetaContentBlockParam::text(turn.text.as_str()));
    }
    BetaMessageParam::user(content)
}

/// Older generations do not know `effort` and answer with an error when they get it.
fn takes_effort(model: &str) -> bool {
    !["claude-haiku-4", "claude-sonnet-4-5", "claude-opus-4-1", "claude-3"]
        .iter()
        .any(|old| model.starts_with(old))
}

/// Models that can fall back to another model on Anthropic's side.
fn has_fallback(model: &str) -> bool {
    ["claude-opus-5", "claude-sonnet-5-5", "claude-sonnet-5-6", "claude-fable-5-1", "claude-fable-5-2"]
        .iter()
        .any(|family| model.starts_with(family))
}

fn from_kind(kind: ApiErrorKind, message: Option<&str>) -> AiError {
    match kind {
        ApiErrorKind::Authentication => AiError::BadKey,
        ApiErrorKind::PaymentRequired => AiError::NoCredit,
        ApiErrorKind::PermissionDenied => AiError::NoAccess,
        ApiErrorKind::NotFound => AiError::NoSuchModel,
        ApiErrorKind::RateLimit => AiError::RateLimited,
        ApiErrorKind::GatewayTimeout | ApiErrorKind::RequestTimeout => AiError::Timeout,
        ApiErrorKind::Overloaded | ApiErrorKind::InternalServerError | ApiErrorKind::ServiceUnavailable => {
            AiError::Overloaded
        }
        _ => AiError::Rejected(message.unwrap_or(t!("no reason given")).to_owned()),
    }
}

fn from_call(error: CallError) -> AiError {
    match error {
        CallError::Api(e) => from_kind(e.kind(), e.message()),
        CallError::Timeout(_) => AiError::Timeout,
        CallError::Connection(_) => AiError::Unreachable,
        other => {
            tracing::warn!(error = %other, "calling Claude failed");
            AiError::Unreachable
        }
    }
}

fn from_stream(error: StreamError) -> AiError {
    match error {
        StreamError::Event(e) => from_kind(e.kind(), e.message()),
        StreamError::Timeout(_) => AiError::Timeout,
        StreamError::Connection(_) => AiError::Unreachable,
        other => {
            tracing::warn!(error = %other, "Claude's answer broke off");
            AiError::Unreachable
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameters_match_the_model_generation() {
        assert!(takes_effort("claude-opus-5-6") && has_fallback("claude-opus-5-6"));
        assert!(takes_effort("claude-haiku-5-5") && !has_fallback("claude-haiku-5-5"));
        assert!(!takes_effort("claude-haiku-4-5") && !has_fallback("claude-haiku-4-5"));
        assert!(takes_effort("claude-sonnet-4-6") && !has_fallback("claude-sonnet-4-6"));
    }
}
