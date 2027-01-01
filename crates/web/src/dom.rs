//! Short functions for talking to the browser.

use std::time::Duration;

use js_sys::{Function, Promise, Reflect};
use leptos::prelude::*;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    Element, HtmlElement, ScrollBehavior, ScrollIntoViewOptions, ScrollLogicalPosition, ScrollToOptions, Storage,
    WheelEvent,
};

fn storage() -> Option<Storage> {
    window().local_storage().ok().flatten()
}

/// Reads from the browser's storage on this device.
pub fn recall(key: &str) -> Option<String> {
    storage()?.get_item(&format!("hubbub.{key}")).ok().flatten()
}

pub fn remember(key: &str, value: &str) {
    if let Some(storage) = storage() {
        let _ = storage.set_item(&format!("hubbub.{key}"), value);
    }
}

/// Like [`remember`], and tells whether it worked.
pub fn keep(key: &str, value: &str) -> bool {
    storage().is_some_and(|storage| storage.set_item(&format!("hubbub.{key}"), value).is_ok())
}

/// What follows after `prefix` in the names of everything that begins with it.
pub fn keys(prefix: &str) -> Vec<String> {
    let Some(storage) = storage() else { return Vec::new() };
    let prefix = format!("hubbub.{prefix}");
    (0..storage.length().unwrap_or(0))
        .filter_map(|i| storage.key(i).ok().flatten()?.strip_prefix(&prefix).map(str::to_owned))
        .collect()
}

pub fn forget(key: &str) {
    if let Some(storage) = storage() {
        let _ = storage.remove_item(&format!("hubbub.{key}"));
    }
}

/// Forgets everything Hubbub saved on this device except its looks and language. For signing out.
pub fn forget_account() {
    const KEPT: [&str; 2] = ["hubbub.look", "hubbub.lang"];
    let Some(storage) = storage() else { return };
    let keys: Vec<String> = (0..storage.length().unwrap_or(0))
        .filter_map(|i| storage.key(i).ok().flatten())
        .filter(|k| k.starts_with("hubbub.") && !KEPT.contains(&k.as_str()))
        .collect();
    for key in keys {
        let _ = storage.remove_item(&key);
    }
}

pub async fn sleep(ms: i32) {
    let promise = Promise::new(&mut |resolve, _| {
        let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
    });
    let _ = JsFuture::from(promise).await;
}

/// Waits until the browser has nothing better to do. Returns `false` where a browser cannot tell.
pub async fn idle() -> bool {
    let wait = Reflect::get(&window(), &"requestIdleCallback".into()).and_then(|f| f.dyn_into::<Function>());
    let Ok(wait) = wait else { return false };
    let promise = Promise::new(&mut |resolve, _| {
        let _ = wait.call1(&window(), &resolve);
    });
    JsFuture::from(promise).await.is_ok()
}

/// Runs once the latest change is on the screen.
pub fn after_paint(f: impl FnOnce() + 'static) {
    request_animation_frame(move || {
        request_animation_frame(f);
    });
}

pub fn later(ms: u64, f: impl FnOnce() + 'static) {
    set_timeout(f, Duration::from_millis(ms));
}

pub fn element(id: &str) -> Option<HtmlElement> {
    document().get_element_by_id(id)?.dyn_into().ok()
}

pub fn focus(id: &str) {
    if let Some(element) = element(id) {
        let _ = element.focus();
    }
}

pub fn scroll_to(element: &Element, at: ScrollLogicalPosition, smooth: bool) {
    let options = ScrollIntoViewOptions::new();
    options.set_block(at);
    options.set_behavior(if smooth && !prefers_still() {
        ScrollBehavior::Smooth
    } else {
        ScrollBehavior::Instant
    });
    element.scroll_into_view_with_scroll_into_view_options(&options);
}

/// Scrolls to a place. From far away it jumps most of the way, so that nobody has to wait.
pub fn glide_to(frame: &HtmlElement, top: i32) {
    let (now, reach) = (frame.scroll_top(), 2 * frame.client_height());
    if prefers_still() {
        return frame.set_scroll_top(top);
    }
    if (now - top).abs() > reach {
        frame.set_scroll_top(top + reach * (now - top).signum());
    }
    let options = ScrollToOptions::new();
    options.set_top(top.into());
    options.set_behavior(ScrollBehavior::Smooth);
    frame.scroll_to_with_scroll_to_options(&options);
}

/// A row of tabs can be wider than its place. Most mice have no wheel for that direction, so the ordinary one does it.
pub fn roll_sideways(event: &WheelEvent) {
    let under = event.target().and_then(|t| t.dyn_into::<Element>().ok());
    let Some(row) = under.and_then(|e| e.closest(".tabs").ok().flatten()) else { return };
    if event.delta_x() == 0.0 && row.scroll_width() > row.client_width() {
        row.set_scroll_left(row.scroll_left() + event.delta_y() as i32);
    }
}

pub fn matches(query: &str) -> bool {
    window().match_media(query).ok().flatten().is_some_and(|m| m.matches())
}

/// A value from the address, such as `x` for `?name=x`.
pub fn query(name: &str) -> Option<String> {
    let query = window().location().search().ok()?;
    let value = |part: &str| part.strip_prefix(name)?.strip_prefix('=').map(str::to_owned);
    query.trim_start_matches('?').split('&').find_map(value)
}

/// Takes it out of the address, so that it does not count again when the page is reloaded.
pub fn forget_query(name: &str) {
    if query(name).is_none() {
        return;
    }
    let location = window().location();
    let (path, query) = (location.pathname().unwrap_or_default(), location.search().unwrap_or_default());
    let is_it = |part: &&str| part.split('=').next() == Some(name);
    let rest: Vec<&str> = query.trim_start_matches('?').split('&').filter(|part| !is_it(part)).collect();
    let address = if rest.is_empty() { path } else { format!("{path}?{}", rest.join("&")) };
    let _ = window().history().and_then(|h| h.replace_state_with_url(&"".into(), "", Some(&address)));
}

pub fn prefers_still() -> bool {
    matches("(prefers-reduced-motion: reduce)")
}

/// One column at a time, as in the style sheets.
pub fn is_narrow() -> bool {
    matches("(max-width: 48rem)")
}

/// A touch screen, without a mouse to hover with.
pub fn is_touch() -> bool {
    matches("(hover: none)")
}

pub async fn copy(text: &str) -> bool {
    let clipboard = window().navigator().clipboard();
    // Without HTTPS the browser does not hand out the clipboard.
    if clipboard.is_undefined() {
        return false;
    }
    JsFuture::from(clipboard.write_text(text)).await.is_ok()
}

/// Asks the device to leave its screen on. That ends with [`let_sleep`], or when nobody looks at the page any more.
pub async fn keep_awake() -> Option<JsValue> {
    let keeper = Reflect::get(&window().navigator(), &"wakeLock".into()).ok()?;
    let request: Function = Reflect::get(&keeper, &"request".into()).ok()?.dyn_into().ok()?;
    let asked: Promise = request.call1(&keeper, &"screen".into()).ok()?.dyn_into().ok()?;
    JsFuture::from(asked).await.ok()
}

pub fn let_sleep(lock: &JsValue) {
    if let Ok(release) = Reflect::get(lock, &"release".into()).and_then(|f| f.dyn_into::<Function>()) {
        let _ = release.call0(lock);
    }
}

/// Minutes from UTC, for example 420 in Vietnam.
pub fn utc_offset(at: i64) -> i32 {
    -(js_sys::Date::new(&JsValue::from_f64(at as f64)).get_timezone_offset() as i32)
}

/// The name of the time zone this device is in, such as `Asia/Ho_Chi_Minh`.
pub fn time_zone() -> String {
    let format = js_sys::Intl::DateTimeFormat::new(&js_sys::Array::new(), &js_sys::Object::new());
    let zone = js_sys::Reflect::get(&format.resolved_options(), &"timeZone".into());
    zone.ok().and_then(|zone| zone.as_string()).unwrap_or_else(|| "UTC".to_owned())
}

/// Whether this device writes 1:30 PM instead of 13:30.
pub fn uses_twelve_hours() -> bool {
    thread_local! {
        static ANSWER: bool = {
            let options = js_sys::Object::new();
            let _ = js_sys::Reflect::set(&options, &"hour".into(), &"numeric".into());
            let format = js_sys::Intl::DateTimeFormat::new(&js_sys::Array::new(), &options);
            js_sys::Reflect::get(&format.resolved_options(), &"hour12".into()).is_ok_and(|v| v.is_truthy())
        };
    }
    ANSWER.with(|answer| *answer)
}

/// Whether the person has just pressed something, inside a frame too.
pub fn pressed() -> bool {
    let read = |from: &JsValue, name: &str| js_sys::Reflect::get(from, &name.into()).ok();
    match read(&window().navigator(), "userActivation") {
        Some(activation) if !activation.is_undefined() => {
            read(&activation, "isActive").is_some_and(|active| active.is_truthy())
        }
        // An older browser cannot tell.
        _ => true,
    }
}

/// Loads a picture as a `data:` address, for a place that cannot load it itself.
pub async fn load_picture(path: &str) -> Option<String> {
    let response: web_sys::Response = JsFuture::from(window().fetch_with_str(path)).await.ok()?.unchecked_into();
    if !response.ok() {
        return None;
    }
    let blob: web_sys::Blob = JsFuture::from(response.blob().ok()?).await.ok()?.unchecked_into();
    let reader = web_sys::FileReader::new().ok()?;
    let read = Promise::new(&mut |resolve, _| {
        let done = Closure::once_into_js(move || {
            let _ = resolve.call0(&JsValue::NULL);
        });
        reader.set_onloadend(Some(done.unchecked_ref()));
        let _ = reader.read_as_data_url(&blob);
    });
    JsFuture::from(read).await.ok()?;
    reader.result().ok()?.as_string()
}

/// Puts what is at an address into the downloads.
pub fn save_as(address: &str, name: &str) {
    if let Ok(link) = document().create_element("a").map(JsCast::unchecked_into::<web_sys::HtmlAnchorElement>) {
        link.set_href(address);
        link.set_download(name);
        link.click();
    }
}

/// Turns the `data:` address of a picture into a file.
pub fn file_from(address: &str, name: &str) -> Option<web_sys::File> {
    let (kind, content) = address.strip_prefix("data:")?.split_once(",")?;
    let mime = kind.strip_suffix(";base64")?;
    if !matches!(mime, "image/png" | "image/jpeg" | "image/webp" | "image/gif") {
        return None;
    }
    // The browser hands out one character for every byte.
    let bytes: Vec<u8> = window().atob(content).ok()?.chars().map(|c| c as u8).collect();
    let options = web_sys::FilePropertyBag::new();
    options.set_type(mime);
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes.as_slice()));
    web_sys::File::new_with_u8_array_sequence_and_options(&parts, name, &options).ok()
}

pub fn now() -> i64 {
    js_sys::Date::now() as i64
}

pub fn origin() -> String {
    window().location().origin().unwrap_or_default()
}

/// Which version of the app this page is: the address of its program, as the server names it too.
pub fn version() -> String {
    let program = document().query_selector("link[rel=preload][href$='.wasm']").ok().flatten();
    program.and_then(|link| link.get_attribute("href")).unwrap_or_default()
}

/// The address of a part that is only loaded when it is needed. `index.html` lists them.
pub fn part(name: &str) -> Option<String> {
    let link = document().query_selector(&format!("link[data-part={name}]")).ok().flatten()?;
    link.get_attribute("href")
}

pub fn reload() {
    let _ = window().location().reload();
}

/// Connects a Rust function to a browser event until the page closes.
pub fn listen<E: JsCast + 'static>(target: &web_sys::EventTarget, name: &str, f: impl Fn(E) + 'static) {
    let closure = Closure::<dyn Fn(web_sys::Event)>::new(move |event: web_sys::Event| f(event.unchecked_into()));
    let _ = target.add_event_listener_with_callback(name, closure.as_ref().unchecked_ref());
    closure.forget();
}

/// Saves a text on the device as a file.
pub fn download_text(name: &str, text: &str) {
    let parts = js_sys::Array::of1(&JsValue::from_str(text));
    let Ok(blob) = web_sys::Blob::new_with_str_sequence(&parts) else { return };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else { return };
    save_as(&url, name);
    later(2_000, move || {
        let _ = web_sys::Url::revoke_object_url(&url);
    });
}
