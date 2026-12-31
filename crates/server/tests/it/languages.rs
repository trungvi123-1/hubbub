//! Everyone reads the app in their own language, even inside the same chat.

use hubbub_protocol::{
    chat::{ChatKind, Via},
    plugin::{PluginInfo, RunReply},
};
use reqwest::Method;
use serde_json::json;

use crate::common::Server;

#[tokio::test]
async fn errors_and_chat_names_follow_the_reader() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let lan = server.user("lan").await.speaking("vi-VN,vi;q=0.9,en;q=0.8");
    assert_eq!(ann.chat_of(ChatKind::Saved).await.title, "Saved messages");
    assert_eq!(lan.chat_of(ChatKind::Saved).await.title, "Tin nhắn đã lưu");

    let nowhere = format!("/chats/{}", uuid::Uuid::nil());
    let (_, english) = ann.fails(Method::GET, &nowhere, json!({})).await;
    let (_, vietnamese) = lan.fails(Method::GET, &nowhere, json!({})).await;
    assert_eq!(english.code, vietnamese.code, "codes are for programs and never change");
    assert_eq!(english.message, "This chat was not found");
    assert_ne!(english.message, vietnamese.message);

    let other = ann.speaking("fr-FR, de;q=0.5");
    assert_eq!(other.fails(Method::GET, &nowhere, json!({})).await.1.message, english.message, "unknown: English");
}

#[tokio::test]
async fn notes_travel_as_data_so_every_device_can_word_them() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await.speaking("vi");
    let lan = server.user("lan").await;
    let group = ann.group("Trip", &[&lan]).await;
    let last = lan.chat(group).await.last_message.unwrap();
    assert!(last.text.is_empty() && last.system.is_some(), "{last:?}");
    assert!(last.words().starts_with("Ann Lee"), "{}", last.words());
}

#[tokio::test]
async fn a_card_keeps_the_language_it_was_made_in() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let lan = server.user("lan").await.speaking("vi");
    let chat = ann.direct(&lan).await;

    let shop: Vec<PluginInfo> = lan.get("/plugins?q=binh%20chon").await;
    assert_eq!(shop[0].manifest.name, "Bình chọn", "the shop is translated, and searching finds the translation");
    let poll: PluginInfo = lan.post(&format!("/plugins/{}/install", shop[0].id), json!({ "grant": [] })).await;
    let call = json!({ "plugin_id": poll.id, "name": "poll", "args": "Ăn gì? | Phở | Bún" });
    let posted = lan.post::<RunReply>(&format!("/chats/{chat}/commands"), call).await.posted.unwrap();

    let press = json!({ "action": "0" });
    let reply: RunReply = ann.post(&format!("/messages/{posted}/card"), press).await;
    assert_eq!(reply.toast.as_deref(), Some("Bạn chọn Phở"));
    let message = ann.message(chat, posted).await;
    assert_eq!(message.via, Some(Via::Plugin { name: "Bình chọn".into(), icon: "📊".into() }));
    let card = serde_json::to_string(&message.card).unwrap();
    assert!(card.contains("1 người đã chọn") && !card.contains("voted"), "{card}");
}
