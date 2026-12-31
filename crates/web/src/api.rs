//! Calls the server's API.

use std::cell::RefCell;

use hubbub_protocol::{ApiErrorBody, lang};
use leptos::prelude::window;
use serde::{Serialize, de::DeserializeOwned};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Headers, Request, RequestInit, Response};

use crate::dom;

pub type Reply<T> = Result<T, ApiErrorBody>;

/// The error code when the server cannot be reached.
pub const OFFLINE: &str = "offline";

type Hook = Box<dyn Fn()>;

thread_local! {
    static SIGNED_OUT: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

/// What to do when the server says the session is no longer valid.
pub fn on_signed_out(f: impl Fn() + 'static) {
    SIGNED_OUT.set(Some(Box::new(f)));
}

pub fn fail(code: &str, message: impl Into<String>) -> ApiErrorBody {
    ApiErrorBody { code: code.to_owned(), message: message.into() }
}

fn offline() -> ApiErrorBody {
    fail(OFFLINE, t!("The server cannot be reached. Try again in a moment"))
}

/// The part every call shares, written once so the WASM file does not grow with every type.
async fn call(method: &str, path: &str, body: Option<String>) -> Reply<String> {
    let init = RequestInit::new();
    init.set_method(method);
    if let Some(body) = &body {
        init.set_body(&JsValue::from_str(body));
    }
    let request = Request::new_with_str_and_init(&format!("/api{path}"), &init).map_err(|_| offline())?;
    introduce(&request.headers());
    if body.is_some() {
        let _ = request.headers().set("content-type", "application/json");
    }
    let response: Response =
        JsFuture::from(window().fetch_with_request(&request)).await.map_err(|_| offline())?.unchecked_into();
    let text = JsFuture::from(response.text().map_err(|_| offline())?).await.map_err(|_| offline())?;
    let text = text.as_string().unwrap_or_default();
    if response.ok() {
        return Ok(text);
    }
    let error = serde_json::from_str(&text).unwrap_or_else(|_| match response.status() {
        502..=504 => offline(),
        status => fail("internal", t!("The server reported an error (code {status})", status)),
    });
    if error.code == "unauthorized" {
        SIGNED_OUT.with_borrow(|hook| {
            if let Some(hook) = hook {
                hook();
            }
        });
    }
    Err(error)
}

/// Tells the server which language to answer in and what time it is here.
pub fn introduce(headers: &Headers) {
    let _ = headers.set("accept-language", lang::current().code());
    let _ = headers.set("x-utc-offset", &dom::utc_offset(dom::now()).to_string());
}

fn read<T: DeserializeOwned>(text: &str) -> Reply<T> {
    let text = if text.is_empty() { "null" } else { text };
    serde_json::from_str(text).map_err(|error| {
        leptos::logging::error!("cannot read the answer: {error}");
        fail("internal", t!("The app is older than the server. Please reload the page"))
    })
}

pub async fn get<T: DeserializeOwned>(path: &str) -> Reply<T> {
    read(&call("GET", path, None).await?)
}

async fn send<T: DeserializeOwned>(method: &str, path: &str, body: &impl Serialize) -> Reply<T> {
    let body = serde_json::to_string(body).map_err(|e| fail("internal", e.to_string()))?;
    read(&call(method, path, Some(body)).await?)
}

pub async fn post<T: DeserializeOwned>(path: &str, body: &impl Serialize) -> Reply<T> {
    send("POST", path, body).await
}

pub async fn patch<T: DeserializeOwned>(path: &str, body: &impl Serialize) -> Reply<T> {
    send("PATCH", path, body).await
}

pub async fn put<T: DeserializeOwned>(path: &str, body: &impl Serialize) -> Reply<T> {
    send("PUT", path, body).await
}

pub async fn remove<T: DeserializeOwned>(path: &str) -> Reply<T> {
    read(&call("DELETE", path, None).await?)
}

/// Calls without sending anything along or needing a result.
pub async fn act(method: &str, path: &str) -> Reply<()> {
    call(method, path, None).await.map(drop)
}

/// Encodes a text so it can be part of an address.
pub fn encode(text: &str) -> String {
    js_sys::encode_uri_component(text).into()
}
