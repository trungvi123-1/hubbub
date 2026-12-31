//! A pretend AI server that speaks both Claude's protocol and `chat/completions`.
//!
//! For development and tests: no real key, no cost, and always the same answers. The API key picks the scene: `wrong`
//! is refused, `broke` has no credit, `slow` answers very slowly, `refuse` declines, `no-usage` belongs to a service that
//! does not know the option for counting tokens. Any other key gets an ordinary answer.

use std::{convert::Infallible, time::Duration};

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{get, post},
};
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};

pub fn router(delay: Duration) -> Router {
    Router::new()
        .route("/v1/models", get(models))
        .route("/v1/messages", post(claude))
        .route("/v1/chat/completions", post(compatible))
        .with_state(delay)
}

fn key(headers: &HeaderMap) -> &str {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    text("x-api-key").or_else(|| text("authorization")?.strip_prefix("Bearer ")).unwrap_or_default()
}

fn refuse(headers: &HeaderMap) -> Option<Response> {
    let (status, kind, message) = match key(headers) {
        "" | "wrong" => (StatusCode::UNAUTHORIZED, "authentication_error", "invalid api key"),
        "broke" => (StatusCode::PAYMENT_REQUIRED, "billing_error", "credit balance is too low"),
        _ => return None,
    };
    let body = json!({ "type": "error", "error": { "type": kind, "message": message } });
    Some((status, Json(body)).into_response())
}

async fn models(headers: HeaderMap) -> Response {
    if let Some(refused) = refuse(&headers) {
        return refused;
    }
    if !headers.contains_key("anthropic-version") {
        return Json(json!({ "object": "list", "data": [{ "id": "pretend-1" }, { "id": "pretend-2" }] }))
            .into_response();
    }
    let model = |id: &str, name: &str| {
        json!({
            "type": "model", "id": id, "display_name": name, "created_at": "2026-12-01T00:00:00Z",
            "capabilities": null, "deprecated_at": null, "lifecycle": "active", "line": null,
            "max_input_tokens": 1_000_000, "max_tokens": 128_000, "retires_at": null,
        })
    };
    Json(json!({
        "data": [model("claude-opus-5-6", "Claude Opus 5.6"), model("claude-haiku-5-5", "Claude Haiku 5.5")],
        "has_more": false, "first_id": "claude-opus-5-6", "last_id": "claude-haiku-5-5",
    }))
    .into_response()
}

/// The text of a turn, whether its content is a string or a list of blocks.
fn text_of(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

fn pictures_in(content: &Value) -> usize {
    content.as_array().map_or(0, |parts| {
        parts.iter().filter(|p| matches!(p["type"].as_str(), Some("image" | "image_url"))).count()
    })
}

/// Writes an answer that fits the job.
fn compose(system: &str, last: &Value) -> String {
    let prompt = text_of(last);
    let pictures = pictures_in(last);
    if pictures > 0 {
        return format!("I can see {pictures} photo(s) from you. (pretend AI)");
    }
    if system.contains("You write plugins") {
        return PLUGIN.to_owned();
    }
    if system.contains("You build widgets") {
        // A second request changes the widget, a request for something broken gets it.
        return match prompt.as_str() {
            p if p.contains("something broken") => {
                "<!-- 💥 Broken -->\n<p>Almost</p>\n<script>nowhere.show()</script>".to_owned()
            }
            p if p.contains("This is the widget as it is now") => {
                WIDGET.replace("Who pays?", "Who pays this time?")
            }
            _ => format!("Here is your widget:\n\n```html\n{WIDGET}```\n"),
        };
    }
    if system.contains("a bot in the chat app Hubbub") {
        // How much it has read says whether it was allowed to.
        let lines = prompt.lines().filter(|line| line.starts_with("[#")).count();
        return format!("Beep! {} ({lines} read)", prompt.lines().last().unwrap_or_default());
    }
    if system.contains("You are answering a widget") {
        return format!("Pretend answer to: {}", prompt.lines().last().unwrap_or_default());
    }
    if system.contains("Write exactly 3 replies") {
        return "Sounds good, let’s do it!\nWhat time do we meet?\nI’m busy that day, maybe next time".to_owned();
    }
    let newest = prompt
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("[#")?.split_once(']'))
        .map_or_else(|| "1".to_owned(), |(number, _)| number.to_owned());
    if system.contains("You sum up the messages") {
        return format!(
            "The weekend is settled.\n\n- Everyone goes to **the beach**, leaving Saturday at 6 am [#{newest}]\n\
             - Lan books the car\n\n**Waiting for you:** are you coming? [#{newest}]"
        );
    }
    if system.contains("in private; nobody else sees this") {
        return format!("According to [#{newest}] it is settled. This is a pretend answer that only you can see.");
    }
    if system.contains("You edit a message") || system.contains("You translate a chat message") {
        let inner = prompt.trim_start_matches("<message>\n").trim_end_matches("\n</message>");
        return format!("{} ✨", inner.trim());
    }
    format!("You said: “{}”. This is the pretend AI answering.", prompt.lines().last().unwrap_or_default())
}

const WIDGET: &str = include_str!("widget.html");

const PLUGIN: &str = r#"//! name: Countdown
//! icon: ⏳
//! about: Counts the days until something nice happens
//! command: /countdown [30 Summer holidays] - How many days to go

fn command(ctx) {
    if ctx.words.len() < 2 {
        return #{ whisper: "Try `/countdown 30 Summer holidays`" };
    }
    let days = parse_int(ctx.words[0]);
    let name = ctx.args.sub_string(ctx.words[0].len());
    name.trim();
    let state = #{ days: days, name: name, cheers: 0 };
    #{ card: view(state), state: state }
}

fn action(ctx) {
    let state = ctx.state;
    state.cheers += 1;
    #{ card: view(state), state: state }
}

fn view(state) {
    card(`${state.days} days until ${state.name}`, [
        meter("Already behind us", 365 - state.days, 365),
        text(`${state.cheers} people are looking forward to it`, "muted"),
        buttons([button("cheer", "Can’t wait! 🎉", "accent")]),
    ])
}
"#;

/// Cuts the answer into words, the way a real AI sends it.
fn pieces(text: &str) -> Vec<String> {
    text.split_inclusive([' ', '\n']).map(str::to_owned).collect()
}

fn stream_of(events: Vec<Event>, delay: Duration) -> Response {
    let events = stream::iter(events).then(move |event| async move {
        tokio::time::sleep(delay).await;
        Ok::<_, Infallible>(event)
    });
    Sse::new(events).keep_alive(KeepAlive::default()).into_response()
}

fn pace(headers: &HeaderMap, delay: Duration) -> Duration {
    if key(headers) == "slow" { Duration::from_millis(400) } else { delay }
}

async fn claude(State(delay): State<Duration>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if let Some(refused) = refuse(&headers) {
        return refused;
    }
    let model = body["model"].as_str().unwrap_or_default();
    let messages = body["messages"].as_array().cloned().unwrap_or_default();
    // Be as strict as the real API, so tests notice requests that are wrong.
    let problem = if messages.first().is_none_or(|m| m["role"] != "user") {
        Some("messages: first message must use the \"user\" role")
    } else if messages.last().is_some_and(|m| m["role"] != "user") {
        Some("This model does not support assistant message prefill")
    } else if ["temperature", "top_p", "top_k"].iter().any(|k| body.get(k).is_some()) {
        Some("sampling parameters are not supported")
    } else if model.starts_with("claude-haiku-4") && body["output_config"].get("effort").is_some() {
        Some("effort is not supported for this model")
    } else {
        None
    };
    if let Some(message) = problem {
        let body = json!({ "type": "error", "error": { "type": "invalid_request_error", "message": message } });
        return (StatusCode::BAD_REQUEST, Json(body)).into_response();
    }

    let refusing = key(&headers) == "refuse";
    let answer = compose(&text_of(&body["system"]), &messages[messages.len() - 1]["content"]);
    let event = |name: &str, data: Value| Event::default().event(name).data(data.to_string());
    let mut events = vec![
        event(
            "message_start",
            json!({
                "type": "message_start",
                "message": {
                    "id": "msg_pretend", "type": "message", "role": "assistant", "model": model, "content": [],
                    "stop_reason": null, "stop_sequence": null, "stop_details": null, "container": null,
                    "context_management": null, "diagnostics": null,
                    "usage": { "input_tokens": 120, "output_tokens": 1, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0 },
                },
            }),
        ),
        event(
            "content_block_start",
            json!({
                "type": "content_block_start", "index": 0,
                "content_block": { "type": "text", "text": "", "citations": null },
            }),
        ),
    ];
    let words = pieces(&answer);
    let count = if refusing { 2 } else { words.len() };
    events.extend(words.iter().take(count).map(|piece| {
        event(
            "content_block_delta",
            json!({
                "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": piece },
            }),
        )
    }));
    let details = refusing.then(|| json!({ "type": "refusal", "category": null, "explanation": null }));
    events.extend([
        event("content_block_stop", json!({ "type": "content_block_stop", "index": 0 })),
        event("message_delta", json!({
            "type": "message_delta",
            "delta": {
                "stop_reason": if refusing { "refusal" } else { "end_turn" },
                "stop_sequence": null, "stop_details": details, "container": null,
            },
            "context_management": null,
            "usage": { "output_tokens": words.len(), "input_tokens": 120, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0 },
        })),
        event("message_stop", json!({ "type": "message_stop" })),
    ]);
    stream_of(events, pace(&headers, delay))
}

async fn compatible(State(delay): State<Duration>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if let Some(refused) = refuse(&headers) {
        return refused;
    }
    // Play a service that does not know the option for counting tokens.
    if key(&headers) == "no-usage" && body.get("stream_options").is_some() {
        let body = json!({ "error": { "message": "Unrecognized request argument supplied: stream_options" } });
        return (StatusCode::BAD_REQUEST, Json(body)).into_response();
    }
    let messages = body["messages"].as_array().cloned().unwrap_or_default();
    let system =
        messages.first().filter(|m| m["role"] == "system").map(|m| text_of(&m["content"])).unwrap_or_default();
    let last = messages.last().map(|m| m["content"].clone()).unwrap_or_default();
    let answer = compose(&system, &last);
    let words = pieces(&answer);
    let chunk = |delta: Value, finish: Value| {
        Event::default()
            .data(json!({ "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }] }).to_string())
    };
    let mut events: Vec<Event> = words.iter().map(|w| chunk(json!({ "content": w }), Value::Null)).collect();
    events.push(chunk(json!({}), json!("stop")));
    if body.get("stream_options").is_some() {
        let usage = json!({ "choices": [], "usage": { "prompt_tokens": 90, "completion_tokens": words.len() } });
        events.push(Event::default().data(usage.to_string()));
    }
    events.push(Event::default().data("[DONE]"));
    stream_of(events, pace(&headers, delay))
}
