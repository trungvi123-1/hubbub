//! Groups with very many people.

use hubbub_protocol::{
    ChatId,
    chat::{Member, MessageKind},
    event::{ChatEvent, ClientFrame, ServerFrame},
};
use reqwest::Method;
use serde_json::json;
use sqlx::{Connection, PgConnection};

use crate::common::{Server, User};

/// Puts people into a group who never sign in.
async fn fill(server: &Server, group: ChatId, people: i32) {
    let mut db = PgConnection::connect(server.database_url()).await.unwrap();
    sqlx::query(
        "with new as (
             insert into users (id, username, display_name, search_text, password_hash)
             select gen_random_uuid(), 'guest_' || n, 'Guest ' || n, 'guest ' || n || ' guest_' || n, ''
             from generate_series(1, $2) n returning id)
         insert into chat_members (chat_id, user_id) select $1, id from new",
    )
    .bind(group)
    .bind(people)
    .execute(&mut db)
    .await
    .unwrap();
    sqlx::query(
        "update chats set member_count = (select count(*) from chat_members where chat_id = $1) where id = $1",
    )
    .bind(group)
    .execute(&mut db)
    .await
    .unwrap();
}

async fn names(user: &User, group: ChatId, query: &str) -> Vec<String> {
    let members: Vec<Member> = user.get(&format!("/chats/{group}/members{query}")).await;
    members.into_iter().map(|m| m.user.username).collect()
}

#[tokio::test]
async fn a_crowd_stays_quick_and_quiet() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let group = ann.group("Everybody", &[&lan]).await;
    fill(&server, group, 1_200).await;
    let mut at_lan = lan.connect().await;
    let mut at_minh = minh.connect().await;

    // Messages reach those who are there, and nobody else.
    let sent = ann.say(group, "Hello everybody").await;
    at_lan.wait_message("Hello everybody").await;
    at_minh.never("a message from a group that is not theirs", |f| matches!(f, ServerFrame::Event { .. })).await;

    // Who types and who has read what would be too much news.
    let mut at_ann = ann.connect().await;
    at_lan.send(&ClientFrame::Typing { chat_id: group, thread_root: None }).await;
    lan.ok(Method::POST, &format!("/chats/{group}/read"), json!({ "seq": sent.seq })).await;
    let small_talk = |f: &ServerFrame| {
        matches!(f, ServerFrame::Typing { .. })
            || matches!(f, ServerFrame::Read { user_id, .. } if *user_id == lan.id())
    };
    at_ann.never("typing or reading", small_talk).await;
    assert_eq!(ann.chat(group).await.peers_read_seq, 0);

    // People come and go without a word, but the number is right.
    ann.ok(Method::POST, &format!("/chats/{group}/members"), json!({ "user_ids": [minh.id()] })).await;
    at_lan
        .wait_event("the new number", |e| matches!(e, ChatEvent::MemberJoined { member_count: 1_203, .. }))
        .await;
    minh.ok(Method::DELETE, &format!("/chats/{group}/members/{}", minh.id()), json!({})).await;
    at_lan.wait_event("one less", |e| matches!(e, ChatEvent::MemberLeft { member_count: 1_202, .. })).await;
    let messages = ann.messages(group).await;
    let last = messages.last().unwrap();
    assert_eq!((last.kind, last.body.as_str()), (MessageKind::Text, "Hello everybody"));

    // The list comes in pages, the most important people first, and can be searched.
    let first = names(&ann, group, "").await;
    assert_eq!((first.len(), first[0].as_str()), (500, "ann_1"));
    let mut all = first;
    for offset in [500, 1_000] {
        all.extend(names(&ann, group, &format!("?offset={offset}")).await);
    }
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 1_202, "nobody twice, nobody missing");
    assert_eq!(names(&ann, group, "?q=Guest%20117").await.len(), 11, "117 and 1170 to 1179");
    assert_eq!(names(&ann, group, "?q=lan").await, ["lan"]);
    assert!(names(&ann, group, "?q=%25").await.is_empty(), "no wildcards");
}
