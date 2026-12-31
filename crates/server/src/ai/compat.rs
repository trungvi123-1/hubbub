//! Every service that speaks `chat/completions`: OpenAI, Gemini, Groq, OpenRouter, Ollama…

use base64::prelude::*;
use hubbub_protocol::ai::AiModel;
use reqwest::{Client, RequestBuilder, Response, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use url::Url;

use super::provider::{AiError, Answer, Ask, Turn, Usage};

/// Stop reading unreasonably long answers, in case a broken service never stops.
const MAX_ANSWER: usize = 256 * 1024;
const MAX_LINE: usize = 1024 * 1024;

pub struct Compat {
    http: Client,
    base: String,
    key: String,
}

impl Compat {
    pub fn new(http: Client, base: Url, key: &str) -> Self {
        Self { http, base: base.as_str().trim_end_matches('/').to_owned(), key: key.to_owned() }
    }

    fn authorized(&self, request: RequestBuilder) -> RequestBuilder {
        // Ollama at home needs no key.
        if self.key.is_empty() { request } else { request.bearer_auth(&self.key) }
    }

    pub async fn models(&self) -> Result<Vec<AiModel>, AiError> {
        #[derive(Deserialize)]
        struct List {
            data: Vec<Item>,
        }
        #[derive(Deserialize)]
        struct Item {
            id: String,
        }
        let response =
            self.authorized(self.http.get(format!("{}/models", self.base))).send().await.map_err(from_reqwest)?;
        let list: List = accept(response).await?.json().await.map_err(from_reqwest)?;
        let mut models: Vec<AiModel> =
            list.data.into_iter().take(500).map(|m| AiModel { name: m.id.clone(), id: m.id }).collect();
        models.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(models)
    }

    pub async fn answer(&self, model: &str, ask: &Ask, out: mpsc::Sender<String>) -> Result<Answer, AiError> {
        let mut messages = vec![json!({ "role": "system", "content": ask.system })];
        messages.extend(ask.turns.iter().map(message));
        let mut body = json!({
            "model": model,
            "messages": messages,
            "stream": true,
            "stream_options": { "include_usage": true },
        });
        let mut response = self.post(&body).await?;
        if response.status() == StatusCode::BAD_REQUEST {
            let problem = response.text().await.unwrap_or_default();
            // Some services do not know the option that counts tokens. Drop it and try again.
            if !problem.contains("stream_options") {
                return Err(explain(StatusCode::BAD_REQUEST, &problem));
            }
            body.as_object_mut().expect("the body is an object").remove("stream_options");
            response = self.post(&body).await?;
        }
        let mut response = accept(response).await?;

        let mut lines = Lines::default();
        let mut answer = Answer::default();
        let mut written = 0;
        while let Some(chunk) = response.chunk().await.map_err(from_reqwest)? {
            for line in lines.push(&chunk)? {
                let Some(data) = line.strip_prefix("data:").map(str::trim) else { continue };
                if data == "[DONE]" {
                    return Ok(answer);
                }
                let Ok(event) = serde_json::from_str::<Value>(data) else { continue };
                if let Some(message) = error_message(&event) {
                    return Err(AiError::Rejected(message));
                }
                if let Some(text) = event["choices"][0]["delta"]["content"].as_str().filter(|t| !t.is_empty()) {
                    written += text.len();
                    if out.send(text.to_owned()).await.is_err() || written > MAX_ANSWER {
                        answer.cut_off = true;
                        return Ok(answer);
                    }
                }
                match event["choices"][0]["finish_reason"].as_str() {
                    Some("length") => answer.cut_off = true,
                    Some("content_filter") => return Err(AiError::Refused),
                    _ => {}
                }
                if let Some(usage) = event["usage"].as_object() {
                    let count = |key: &str| usage.get(key).and_then(Value::as_i64).unwrap_or_default();
                    answer.usage = Usage { input: count("prompt_tokens"), output: count("completion_tokens") };
                }
            }
        }
        Ok(answer)
    }

    async fn post(&self, body: &Value) -> Result<Response, AiError> {
        self.authorized(self.http.post(format!("{}/chat/completions", self.base)))
            .json(body)
            .send()
            .await
            .map_err(from_reqwest)
    }
}

fn message(turn: &Turn) -> Value {
    let role = if turn.from_user { "user" } else { "assistant" };
    if turn.images.is_empty() {
        return json!({ "role": role, "content": turn.text });
    }
    let mut parts: Vec<Value> = turn
        .images
        .iter()
        .map(|p| {
            let url = format!("data:{};base64,{}", p.mime, BASE64_STANDARD.encode(&p.bytes));
            json!({ "type": "image_url", "image_url": { "url": url } })
        })
        .collect();
    if !turn.text.is_empty() {
        parts.push(json!({ "type": "text", "text": turn.text }));
    }
    json!({ "role": role, "content": parts })
}

async fn accept(response: Response) -> Result<Response, AiError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    Err(explain(status, &response.text().await.unwrap_or_default()))
}

fn explain(status: StatusCode, body: &str) -> AiError {
    let message = serde_json::from_str::<Value>(body).ok().and_then(|v| error_message(&v));
    match status.as_u16() {
        401 => AiError::BadKey,
        402 => AiError::NoCredit,
        403 => AiError::NoAccess,
        404 => AiError::NoSuchModel,
        // OpenAI reports an empty account with 429, the same code as for going too fast.
        429 if body.contains("insufficient_quota") => AiError::NoCredit,
        429 => AiError::RateLimited,
        408 | 504 => AiError::Timeout,
        500..=599 => AiError::Overloaded,
        300..=399 => AiError::Rejected(t!("this address redirects elsewhere, enter the final address").into()),
        code => AiError::Rejected(message.unwrap_or_else(|| t!("error code {code}", code))),
    }
}

/// Everyone wraps errors differently: an object, a string or even a list.
fn error_message(value: &Value) -> Option<String> {
    let value = value.as_array().and_then(|a| a.first()).unwrap_or(value);
    let error = value.get("error").filter(|e| !e.is_null())?;
    let text = error["message"].as_str().or_else(|| error.as_str()).unwrap_or(t!("no reason given"));
    Some(text.chars().take(300).collect())
}

fn from_reqwest(error: reqwest::Error) -> AiError {
    if error.is_timeout() {
        return AiError::Timeout;
    }
    tracing::debug!(%error, "calling the AI service failed");
    AiError::Unreachable
}

/// Splits lines out of data that arrives in pieces. One letter can be cut in half between two pieces.
#[derive(Default)]
struct Lines {
    pending: Vec<u8>,
}

impl Lines {
    fn push(&mut self, chunk: &[u8]) -> Result<Vec<String>, AiError> {
        self.pending.extend_from_slice(chunk);
        let mut lines = Vec::new();
        while let Some(end) = self.pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            lines.push(String::from_utf8_lossy(&line).trim_end().to_owned());
        }
        if self.pending.len() > MAX_LINE {
            return Err(AiError::Rejected(t!("the answer is not in the expected format").into()));
        }
        Ok(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_survive_being_cut_in_the_middle_of_a_letter() {
        let text = "data: {\"a\":\"Crème brûlée, đúng vị\"}\r\n\r\ndata: [DONE]\n".as_bytes();
        for size in 1..12 {
            let mut lines = Lines::default();
            let all: Vec<String> = text.chunks(size).flat_map(|c| lines.push(c).unwrap()).collect();
            assert_eq!(all, ["data: {\"a\":\"Crème brûlée, đúng vị\"}", "", "data: [DONE]"], "every {size} bytes");
        }
    }

    #[test]
    fn errors_are_translated() {
        let quota = r#"{"error":{"message":"You exceeded your current quota","code":"insufficient_quota"}}"#;
        assert_eq!(explain(StatusCode::TOO_MANY_REQUESTS, quota), AiError::NoCredit);
        assert_eq!(explain(StatusCode::TOO_MANY_REQUESTS, "{}"), AiError::RateLimited);
        assert_eq!(explain(StatusCode::UNAUTHORIZED, ""), AiError::BadKey);
        let gemini = r#"[{"error":{"code":400,"message":"API key not valid"}}]"#;
        assert_eq!(explain(StatusCode::BAD_REQUEST, gemini), AiError::Rejected("API key not valid".into()));
        assert_eq!(
            explain(StatusCode::BAD_REQUEST, r#"{"error":"missing model"}"#),
            AiError::Rejected("missing model".into())
        );
    }
}
