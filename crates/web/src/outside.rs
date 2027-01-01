//! Hubbub outside of its window: installing it, and notifications while it is closed. `static/sw.js` does the part that
//! runs without a window.

use std::{cell::Cell, pin::pin};

use futures_util::{FutureExt, select};
use hubbub_protocol::push::{PushKey, Subscribe};
use js_sys::{Function, Promise, Reflect};
use leptos::{prelude::*, task::spawn_local};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    MessageEvent, Notification, PushManager, PushSubscription, PushSubscriptionOptionsInit,
    ServiceWorkerContainer, ServiceWorkerRegistration,
};

use crate::{api, dom, state::App};

/// Why this device hears nothing while Hubbub is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deaf {
    /// Only apps on the home screen may, on iPhones.
    InstallFirst,
    /// The page was not opened over HTTPS, or the browser is too old.
    Unsupported,
    /// The browser does not talk to its maker's service. Brave leaves that off until somebody turns it on.
    Blocked,
    /// Our server did not answer.
    Unreachable,
}

impl Deaf {
    pub fn why(self) -> &'static str {
        match self {
            Self::InstallFirst => t!(
                "To get them on an iPhone or iPad while Hubbub is closed, tap Share, then “Add to Home Screen”, and open Hubbub from there"
            ),
            Self::Unsupported => t!("This browser only shows them while Hubbub is open"),
            Self::Blocked => t!(
                "This browser only shows them while Hubbub is open. In Brave, turn on “Use Google services for push messaging” under Privacy and security in its settings, then switch this off and on again"
            ),
            Self::Unreachable => t!("The server cannot be reached. Try again in a moment"),
        }
    }
}

thread_local! {
    static HEARS: Cell<bool> = const { Cell::new(false) };
}

/// Whether the server sends notifications to this browser. The worker shows them while the page is hidden.
pub fn hears() -> bool {
    HEARS.get()
}

fn has(target: &JsValue, name: &str) -> bool {
    Reflect::get(target, &name.into()).is_ok_and(|value| !value.is_undefined() && !value.is_null())
}

/// Browsers only offer it over HTTPS and on localhost.
fn workers() -> Option<ServiceWorkerContainer> {
    let navigator = window().navigator();
    has(&navigator, "serviceWorker").then(|| navigator.service_worker())
}

/// Called once, when the app starts.
pub fn start(app: App) {
    let offered = move || app.installable.set(has(&window(), "hubbubInstall"));
    offered();
    dom::listen::<web_sys::Event>(&window(), "hubbub-install", move |_| offered());

    let Some(workers) = workers() else { return };
    dom::listen::<MessageEvent>(&workers, "message", move |event| {
        // Somebody tapped a notification.
        if let Some(address) = Reflect::get(&event.data(), &"open".into()).ok().and_then(|a| a.as_string()) {
            app.go_to(&address);
        }
    });
    let started = workers.register("/sw.js");
    spawn_local(async move {
        if let Err(error) = JsFuture::from(started).await {
            leptos::logging::warn!("the worker did not start: {error:?}");
        }
    });
}

/// The worker, once it is running. Some browsers never let it start.
async fn worker() -> Option<ServiceWorkerRegistration> {
    let ready = JsFuture::from(workers()?.ready().ok()?).fuse();
    let late = dom::sleep(8_000).fuse();
    select! {
        worker = pin!(ready) => worker.ok()?.dyn_into().ok(),
        _ = pin!(late) => None,
    }
}

// ---- Installing ----

pub fn is_installed() -> bool {
    dom::matches("(display-mode: standalone)")
        || has(&window().navigator(), "standalone") && {
            Reflect::get(&window().navigator(), &"standalone".into()).is_ok_and(|on| on.is_truthy())
        }
}

/// iPhones and iPads. A newer iPad says that it is a Mac, but no Mac has a touch screen.
pub fn is_apple_mobile() -> bool {
    let navigator = window().navigator();
    let agent = navigator.user_agent().unwrap_or_default();
    let touch = Reflect::get(&navigator, &"maxTouchPoints".into()).ok().and_then(|n| n.as_f64()).unwrap_or(0.0);
    agent.contains("iPhone") || agent.contains("iPad") || agent.contains("Macintosh") && touch > 1.0
}

pub fn is_android() -> bool {
    window().navigator().user_agent().unwrap_or_default().contains("Android")
}

/// The app whose built-in browser this is. Links from its chats open there, but such a browser hands out no microphone and
/// shows no notifications.
pub fn host_app() -> Option<&'static str> {
    host_in(&window().navigator().user_agent().unwrap_or_default())
}

fn host_in(agent: &str) -> Option<&'static str> {
    const APPS: [(&str, &str); 11] = [
        ("Orca-Android", "Messenger"),
        ("MESSENGER", "Messenger"),
        ("MessengerForiOS", "Messenger"),
        ("FB_IAB", "Facebook"),
        ("FBAN", "Facebook"),
        ("FBAV", "Facebook"),
        ("Instagram", "Instagram"),
        ("Zalo", "Zalo"),
        ("BytedanceWebview", "TikTok"),
        ("musical_ly", "TikTok"),
        ("TikTok", "TikTok"),
    ];
    APPS.into_iter().find(|(mark, _)| agent.contains(mark)).map(|(_, name)| name)
}

/// Opens this page in the browser of the device, as far as the app around it allows that.
pub fn leave_host() {
    let location = window().location();
    let address = location.href().unwrap_or_default();
    let Some((scheme, rest)) = address.split('#').next().and_then(|address| address.split_once("://")) else {
        return;
    };
    let way_out = if is_android() {
        format!("intent://{rest}#Intent;scheme={scheme};action=android.intent.action.VIEW;end")
    } else {
        format!("x-safari-{scheme}://{rest}")
    };
    let _ = location.set_href(&way_out);
}

/// Lets the browser ask whether to install Hubbub. It only does so right after a click.
pub fn install() {
    let Ok(offer) = Reflect::get(&window(), &"hubbubInstall".into()) else { return };
    if let Ok(prompt) = Reflect::get(&offer, &"prompt".into()).and_then(|f| f.dyn_into::<Function>()) {
        let _ = prompt.call0(&offer);
    }
}

// ---- Notifications ----

/// Asks the browser to listen while Hubbub is closed, and tells the server how to reach it.
pub async fn listen() -> Result<(), Deaf> {
    if is_apple_mobile() && !is_installed() {
        return Err(Deaf::InstallFirst);
    }
    if !has(&window(), "PushManager") {
        return Err(Deaf::Unsupported);
    }
    let manager = worker().await.and_then(|w| w.push_manager().ok()).ok_or(Deaf::Unsupported)?;
    let PushKey { key } = api::get("/push/key").await.map_err(|_| Deaf::Unreachable)?;
    let subscription = match subscribe(&manager, &key).await {
        Some(subscription) => subscription,
        None => {
            // One that was made for another server's key is in the way.
            current(&manager)
                .await
                .ok_or(Deaf::Blocked)?
                .unsubscribe()
                .map(JsFuture::from)
                .map_err(|_| Deaf::Blocked)?
                .await
                .map_err(|_| Deaf::Blocked)?;
            subscribe(&manager, &key).await.ok_or(Deaf::Blocked)?
        }
    };
    let told: Subscribe = js_sys::JSON::stringify(&subscription)
        .ok()
        .and_then(|text| serde_json::from_str(&String::from(text)).ok())
        .ok_or(Deaf::Unsupported)?;
    api::put::<()>("/push", &told).await.map_err(|_| Deaf::Unreachable)?;
    HEARS.set(true);
    Ok(())
}

async fn subscribe(manager: &PushManager, key: &str) -> Option<PushSubscription> {
    let options = PushSubscriptionOptionsInit::new();
    options.set_user_visible_only(true);
    options.set_application_server_key(&key.into());
    let asked: Promise = manager.subscribe_with_options(&options).ok()?;
    JsFuture::from(asked).await.ok()?.dyn_into().ok()
}

async fn current(manager: &PushManager) -> Option<PushSubscription> {
    JsFuture::from(manager.get_subscription().ok()?).await.ok()?.dyn_into().ok()
}

/// Nobody wakes this browser up any more.
pub async fn stop_listening() {
    HEARS.set(false);
    let _ = api::act("DELETE", "/push").await;
    forget().await;
}

/// The same after signing out, when the server has forgotten this browser already.
pub async fn forget() {
    HEARS.set(false);
    if workers().is_none() || !has(&window(), "PushManager") {
        return;
    }
    if let Some(manager) = worker().await.and_then(|w| w.push_manager().ok())
        && let Some(subscription) = current(&manager).await
        && let Ok(done) = subscription.unsubscribe()
    {
        let _ = JsFuture::from(done).await;
    }
}

/// Shows a notification that leads to `address`. A new one replaces the last one with the same tag.
pub fn show(app: App, title: &str, body: &str, tag: &str, address: String) {
    let options = web_sys::NotificationOptions::new();
    options.set_body(body);
    options.set_tag(tag);
    options.set_icon("/icon-192.png");
    options.set_badge("/badge.png");
    let _ = Reflect::set(&options, &"renotify".into(), &JsValue::TRUE);
    let data = js_sys::Object::new();
    let _ = Reflect::set(&data, &"url".into(), &address.as_str().into());
    options.set_data(&data);
    let title = title.to_owned();
    spawn_local(async move {
        // Phones only take them from the worker.
        let from_worker = match worker().await {
            Some(worker) => match worker.show_notification_with_options(&title, &options) {
                Ok(shown) => JsFuture::from(shown).await.is_ok(),
                Err(_) => false,
            },
            None => false,
        };
        if from_worker {
            return;
        }
        let Ok(notification) = Notification::new_with_options(&title, &options) else { return };
        let shown = notification.clone();
        let on_click = wasm_bindgen::closure::Closure::once_into_js(move || {
            let _ = window().focus();
            shown.close();
            app.go_to(&address);
        });
        notification.set_onclick(Some(on_click.unchecked_ref()));
    });
}

/// Takes back a notification that has nothing more to say.
pub fn clear(tag: String) {
    if workers().is_none() || !crate::prefs::alerts() {
        return;
    }
    spawn_local(async move {
        let Some(worker) = worker().await else { return };
        let filter = js_sys::Object::new();
        let _ = Reflect::set(&filter, &"tag".into(), &tag.into());
        let Ok(find) = Reflect::get(&worker, &"getNotifications".into()) else { return };
        let Ok(found) = find.unchecked_into::<Function>().call1(&worker, &filter) else { return };
        let Ok(found) = JsFuture::from(found.unchecked_into::<Promise>()).await else { return };
        for notification in js_sys::Array::from(&found) {
            notification.unchecked_into::<Notification>().close();
        }
    });
}

/// The number on the icon of the installed app.
pub fn count(unread: i64) {
    let navigator = window().navigator();
    let name = if unread > 0 { "setAppBadge" } else { "clearAppBadge" };
    if let Ok(set) = Reflect::get(&navigator, &name.into()).and_then(|f| f.dyn_into::<Function>()) {
        let _ = if unread > 0 { set.call1(&navigator, &(unread as f64).into()) } else { set.call0(&navigator) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_browsers_inside_other_apps() {
        for (agent, app) in [
            (
                "Mozilla/5.0 (Linux; Android 10; K; wv) Chrome/157.0.0.0 Mobile Safari/537.36 [FB_IAB/FB4A;FBAV/591.1;]",
                Some("Facebook"),
            ),
            (
                "Mozilla/5.0 (Linux; Android 10; K; wv) Chrome/157.0.0.0 [FB_IAB/Orca-Android;FBAV/500.0;]",
                Some("Messenger"),
            ),
            (
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) [FBAN/MessengerForiOS;FBAV/500.0]",
                Some("Messenger"),
            ),
            (
                "Mozilla/5.0 (Linux; Android 17; ) Chrome/157.0.0.0 Mobile Safari/537.36 Zalo android/261202911",
                Some("Zalo"),
            ),
            ("Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 Chrome/159.0.0.0 Mobile Safari/537.36", None),
            (
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) Version/26.6.1 Mobile/15E148 Safari/604.1",
                None,
            ),
        ] {
            assert_eq!(host_in(agent), app, "{agent}");
        }
    }
}
