use hubbub_protocol::{chat::SearchHit, user::User as Profile};
use reqwest::Method;
use serde_json::json;

use crate::common::{Server, User};

async fn find(user: &User, q: &str) -> Vec<String> {
    let q: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
    user.get::<Vec<SearchHit>>(&format!("/search?q={q}")).await.into_iter().map(|h| h.message.body).collect()
}

#[tokio::test]
async fn finds_vietnamese_with_or_without_accents() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let chat = ann.direct(&lan).await;
    ann.say(chat, "Hoá đơn điện for December").await;
    lan.say(chat, "Why is the điện bill so high").await;
    lan.say(chat, "See https://dien.example.com").await;

    assert_eq!(find(&ann, "hoa don").await, ["Hoá đơn điện for December"]);
    assert_eq!(find(&ann, "HOÁ ĐƠN").await.len(), 1);
    assert_eq!(find(&ann, "điện").await.len(), 3);
    assert_eq!(find(&ann, "di").await.len(), 3, "half-typed words match");
    assert_eq!(find(&ann, "dien từ:@lan").await.len(), 2);
    assert_eq!(find(&ann, "dien from:@la").await.len(), 2, "half-typed names match too");
    let lanh = server.user("lanh").await;
    lanh.say(lanh.direct(&ann).await, "Is the điện back?").await;
    assert_eq!(find(&ann, "dien from:@la").await.len(), 3);
    assert_eq!(find(&ann, "dien from:@lan").await.len(), 2, "a whole name means that person alone");
    assert_eq!(find(&ann, "co:link").await, ["See https://dien.example.com"]);
    assert_eq!(find(&ann, "điện before:2020-01-01").await.len(), 0);
    assert!(find(&minh, "điện").await.is_empty(), "other people's messages stay hidden");
    assert_eq!(find(&ann, "' ; drop table messages -- & | !").await.len(), 0);

    let body = json!({ "body": "Paid already" });
    let message = ann.messages(chat).await.remove(0);
    ann.ok(Method::PATCH, &format!("/messages/{}", message.id), body).await;
    assert!(find(&ann, "hoá đơn").await.is_empty(), "editing a message changes what finds it");
    assert_eq!(find(&ann, "paid alr").await.len(), 1);
}

#[tokio::test]
async fn finds_people() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    server.user("lan").await;
    server.user("minh").await;
    let find = |q: &'static str| {
        let ann = ann.clone();
        async move {
            ann.get::<Vec<Profile>>(&format!("/users?q={q}"))
                .await
                .into_iter()
                .map(|u| u.username)
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(find("nguyen").await, ["lan"]);
    assert_eq!(find("@min").await, ["minh"]);
    assert_eq!(find("Tr%E1%BA%A7n").await, ["minh"]);
    assert!(find("ann_1").await.is_empty(), "not yourself");
    assert!(find("%25").await.is_empty(), "SQL wildcards are ordinary characters");
    assert!(find("_").await.is_empty());
}

#[tokio::test]
async fn suggests_people_you_already_know() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let known = || async {
        ann.get::<Vec<Profile>>("/users?q=").await.into_iter().map(|u| u.username).collect::<Vec<_>>()
    };
    assert!(known().await.is_empty());

    let direct = ann.direct(&lan).await;
    ann.group("Group", &[&lan, &minh]).await;
    ann.say(direct, "Hello Lan").await;
    assert_eq!(known().await, ["lan", "minh"], "everyone once, most recent first");
}
