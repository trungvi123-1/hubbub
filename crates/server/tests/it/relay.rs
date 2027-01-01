//! Calls that go through the server because the devices find no direct line.

use futures_util::{SinkExt, StreamExt};
use hubbub_protocol::{
    ChatId, Uuid,
    call::{CallId, JoinCall, JoinedCall, LeaveCall, RelayAsk, RelayNews, SeatId, Sending},
};
use reqwest::Method;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Error, Message as Ws, client::IntoClientRequest},
};

use crate::common::{PATIENCE, Server, User};

/// What packets begin with: a voice, and a picture of the camera.
const VOICE: u8 = 0;
const CAMERA: u8 = 1;

struct Way(WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>);

async fn join(user: &User, chat: ChatId) -> (SeatId, JoinedCall) {
    let seat = Uuid::new_v4();
    let request = JoinCall { seat, video: false, on: Sending { sound: true, ..Sending::default() } };
    (seat, user.post(&format!("/chats/{chat}/call"), request).await)
}

/// The number of the HTTP status when it is refused.
async fn way(user: &User, call: CallId, seat: SeatId) -> Result<Way, u16> {
    let address = format!("{}/api/calls/{call}/relay/{seat}", user.base.replace("http", "ws"));
    let mut request = address.into_client_request().unwrap();
    request.headers_mut().insert("cookie", user.cookie.parse().unwrap());
    request.headers_mut().insert("origin", user.base.parse().unwrap());
    match connect_async(request).await {
        Ok((stream, _)) => Ok(Way(stream)),
        Err(Error::Http(response)) => Err(response.status().as_u16()),
        Err(error) => panic!("{error}"),
    }
}

impl Way {
    async fn ask(&mut self, ask: &RelayAsk) {
        self.0.send(Ws::text(serde_json::to_string(ask).unwrap())).await.unwrap();
    }

    async fn send(&mut self, packet: &[u8]) {
        self.0.send(Ws::binary(packet.to_vec())).await.unwrap();
    }

    async fn next(&mut self) -> Option<Ws> {
        loop {
            match tokio::time::timeout(PATIENCE, self.0.next()).await.expect("nothing came")? {
                Ok(Ws::Ping(_) | Ws::Pong(_)) => {}
                Ok(Ws::Close(_)) | Err(_) => return None,
                Ok(message) => return Some(message),
            }
        }
    }

    async fn news(&mut self) -> RelayNews {
        match self.next().await {
            Some(Ws::Text(text)) => serde_json::from_str(&text).unwrap(),
            other => panic!("not news: {other:?}"),
        }
    }

    async fn packet(&mut self) -> (SeatId, Vec<u8>) {
        match self.next().await {
            Some(Ws::Binary(packet)) => (Uuid::from_slice(&packet[..16]).unwrap(), packet[16..].to_vec()),
            other => panic!("not a packet: {other:?}"),
        }
    }
}

fn here(seats: &[SeatId]) -> RelayNews {
    RelayNews::Here { seats: seats.to_vec() }
}

#[tokio::test]
async fn packets_go_to_those_who_need_them() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let group = ann.group("Lake", &[&lan, &minh]).await;
    let (a, joined) = join(&ann, group).await;
    assert!(joined.through_server);
    let call = joined.call.id;
    let ((b, _), (c, _)) = (join(&lan, group).await, join(&minh, group).await);

    let mut at_ann = way(&ann, call, a).await.ok().unwrap();
    assert_eq!(at_ann.news().await, here(&[]));
    let mut at_lan = way(&lan, call, b).await.ok().unwrap();
    assert_eq!((at_ann.news().await, at_lan.news().await), (here(&[b]), here(&[a])));
    let mut at_minh = way(&minh, call, c).await.ok().unwrap();
    assert_eq!(at_minh.news().await, here(&[a, b]));
    assert_eq!((at_ann.news().await, at_lan.news().await), (here(&[b, c]), here(&[a, c])));

    // Words are for one of them, and say who they are from.
    at_ann.ask(&RelayAsk::Say { to: b, text: "a key".into() }).await;
    assert_eq!(at_lan.news().await, RelayNews::Said { from: a, text: "a key".into() });
    // Without anybody to send it to, a packet goes nowhere.
    at_ann.send(&[VOICE, 1]).await;
    at_ann.ask(&RelayAsk::To { seats: vec![b] }).await;
    at_ann.send(&[CAMERA, 2]).await;
    assert_eq!(at_lan.packet().await, (a, vec![CAMERA, 2]));
    at_ann.ask(&RelayAsk::To { seats: vec![b, c, Uuid::new_v4()] }).await;
    at_ann.send(&[VOICE, 3]).await;
    assert_eq!(at_lan.packet().await, (a, vec![VOICE, 3]));
    assert_eq!(at_minh.packet().await, (a, vec![VOICE, 3]), "the first thing that was meant for Minh");

    // Nonsense changes nothing.
    at_ann.0.send(Ws::text("{\"r\":\"what\"}")).await.unwrap();
    at_ann.send(&[]).await;
    at_ann.send(&[VOICE, 4]).await;
    assert_eq!(at_lan.packet().await, (a, vec![VOICE, 4]));

    // A device that lost its connection comes back to the same place, and the old one is closed.
    let mut again = way(&lan, call, b).await.ok().unwrap();
    assert_eq!(again.news().await, here(&[a, c]));
    assert!(at_lan.next().await.is_none());
    assert_eq!(at_ann.news().await, here(&[c, b]));
    at_ann.send(&[VOICE, 5]).await;
    assert_eq!(again.packet().await, (a, vec![VOICE, 5]));

    // Whoever leaves the call is out here too.
    lan.ok(Method::POST, &format!("/calls/{call}/leave"), LeaveCall { seat: b }).await;
    assert!(again.next().await.is_none());
    assert_eq!(at_ann.news().await, here(&[c]));
    drop(at_minh);
    assert_eq!(at_ann.news().await, here(&[]));
}

#[tokio::test]
async fn only_those_in_the_call_get_in() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let chat = ann.direct(&lan).await;
    let (seat, joined) = join(&ann, chat).await;
    let call = joined.call.id;
    assert_eq!(way(&lan, call, seat).await.err(), Some(404), "somebody else's seat");
    assert_eq!(way(&minh, call, Uuid::new_v4()).await.err(), Some(404));
    assert_eq!(way(&ann, Uuid::new_v4(), seat).await.err(), Some(404), "another call");
    let mut nobody = ann.clone();
    nobody.cookie = "hubbub_session=x".into();
    assert_eq!(way(&nobody, call, seat).await.err(), Some(401));
    assert!(way(&ann, call, seat).await.is_ok());

    ann.ok(Method::POST, &format!("/calls/{call}/leave"), LeaveCall { seat }).await;
    assert_eq!(way(&ann, call, seat).await.err(), Some(404), "it is over");

    // Whoever runs the server can do without it.
    let quiet = Server::with(|config| config.calls.through_server = false).await;
    let (ann, lan) = (quiet.user("ann_1").await, quiet.user("lan").await);
    let chat = ann.direct(&lan).await;
    let (seat, joined) = join(&ann, chat).await;
    assert!(!joined.through_server);
    assert_eq!(way(&ann, joined.call.id, seat).await.err(), Some(404));
}
