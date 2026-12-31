use std::io::Cursor;

use hubbub_protocol::{
    FileId,
    chat::{Chat, Message, MessagePage, SendMessage},
    file::{FileInfo, FileKind, SharedFile, StartUpload, UploadTicket, Voice},
    limits,
    user::Me,
};
use hubbub_server::config::S3Config;
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto::Builder,
};
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use reqwest::{Client, Method, StatusCode, header};
use s3s::{auth::SimpleAuth, service::S3ServiceBuilder};
use serde_json::json;
use tokio::net::TcpListener;

use crate::common::{Server, User};

fn photo(width: u32, height: u32) -> Vec<u8> {
    let image = RgbImage::from_fn(width, height, |x, y| Rgb([(x % 256) as u8, (y % 256) as u8, 90]));
    let mut out = Cursor::new(Vec::new());
    DynamicImage::from(image).write_to(&mut out, ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

async fn begin(user: &User, kind: FileKind, name: &str, mime: &str, size: usize) -> UploadTicket {
    let request =
        StartUpload { kind, name: name.into(), mime: mime.into(), size: size as i64, voice: None, secret: None };
    user.post("/files", request).await
}

/// Sends the content where the server says, like a browser.
async fn push(user: &User, ticket: &UploadTicket, bytes: Vec<u8>) -> StatusCode {
    if let Some(size) = ticket.part_bytes {
        let mut last = StatusCode::NO_CONTENT;
        for (number, part) in bytes.chunks(size as usize).enumerate().rev() {
            last = push_part(user, ticket, number as i64, part.to_vec()).await;
            if !last.is_success() {
                break;
            }
        }
        return last;
    }
    let request = match ticket.url.strip_prefix("/api") {
        Some(path) => user.request(Method::PUT, path),
        None => Client::new().put(&ticket.url),
    };
    request.body(bytes).send().await.unwrap().status()
}

async fn push_part(user: &User, ticket: &UploadTicket, number: i64, part: Vec<u8>) -> StatusCode {
    let path = format!("{}?part={number}", ticket.url.strip_prefix("/api").unwrap());
    user.request(Method::PUT, &path).body(part).send().await.unwrap().status()
}

pub async fn upload(user: &User, kind: FileKind, name: &str, mime: &str, bytes: Vec<u8>) -> FileInfo {
    let ticket = begin(user, kind, name, mime, bytes.len()).await;
    let status = push(user, &ticket, bytes).await;
    assert!(status.is_success(), "{status}");
    user.post(&format!("/files/{}/complete", ticket.file_id), json!({})).await
}

async fn send_files(user: &User, chat: uuid::Uuid, files: Vec<FileId>) -> Message {
    user.say_with(chat, SendMessage { files, ..Default::default() }).await
}

/// What every storage has to be able to do.
async fn round_trip(server: &Server) {
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let chat = ann.direct(&lan).await;

    let photo = upload(&ann, FileKind::Photo, "beach.jpg", "image/jpeg", photo(3_000, 1_500)).await;
    assert_eq!((photo.width, photo.height, photo.mime.as_str()), (Some(2_560), Some(1_280), "image/jpeg"));
    let document = upload(&ann, FileKind::File, "Résumé Q4.txt", "text/plain", vec![b'x'; 20_000_000]).await;
    let message = send_files(&ann, chat, vec![photo.id, document.id]).await;
    assert_eq!(message.files.iter().map(|f| f.id).collect::<Vec<_>>(), [photo.id, document.id]);
    assert_eq!(lan.chat(chat).await.last_message.unwrap().words(), "Photo");

    let fetch = |user: User, path: String| async move {
        let response = user.request(Method::GET, &path).send().await.unwrap();
        let location = response.headers().get(header::LOCATION).map(|l| l.to_str().unwrap().to_owned());
        match location {
            // Direct cloud storage: a signed link, without our cookie.
            Some(url) => Client::new().get(url).send().await.unwrap(),
            None => response,
        }
    };
    let response = fetch(lan.clone(), format!("/files/{}", document.id)).await;
    assert_eq!(response.status(), 200);
    let disposition = response.headers()[header::CONTENT_DISPOSITION].to_str().unwrap().to_owned();
    assert!(
        disposition.starts_with("attachment") && disposition.contains("R%C3%A9sum%C3%A9%20Q4"),
        "{disposition}"
    );
    assert_eq!(response.bytes().await.unwrap().len(), 20_000_000);

    let thumb = fetch(lan.clone(), format!("/files/{}/thumb", photo.id)).await.bytes().await.unwrap();
    let thumb = image::load_from_memory(&thumb).unwrap();
    assert_eq!((thumb.width(), thumb.height()), (560, 280));

    // For widgets it comes straight from the server, and only when it was sent to their chat.
    let elsewhere = ann.group("Lake", &[&lan]).await;
    let small = |chat| format!("/files/{}/thumb?chat={chat}", photo.id);
    let response = lan.request(Method::GET, &small(chat)).send().await.unwrap();
    assert_eq!(
        (response.status().as_u16(), response.headers()[header::CONTENT_TYPE].to_str().unwrap()),
        (200, "image/jpeg")
    );
    assert_eq!(lan.fails(Method::GET, &small(elsewhere), json!({})).await.0, 404);

    // Outsiders cannot get it, even when they know the id.
    for path in [format!("/files/{}", document.id), format!("/files/{}/thumb", photo.id)] {
        assert_eq!(minh.fails(Method::GET, &path, json!({})).await.0, 404);
    }
    // Without access to the message there is no access to the file.
    ann.ok(Method::DELETE, &format!("/messages/{}", message.id), json!({})).await;
    assert_eq!(lan.fails(Method::GET, &format!("/files/{}", document.id), json!({})).await.0, 404);
}

#[tokio::test]
async fn local_folder() {
    round_trip(&Server::start().await).await;
}

/// A real S3 server (written in Rust) that checks signatures like Amazon does.
async fn s3(direct: bool) -> (S3Config, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("hubbub")).unwrap();
    let mut builder = S3ServiceBuilder::new(s3s_fs::FileSystem::new(root.path()).unwrap());
    builder.set_auth(SimpleAuth::from_single("access", "secret-123"));
    let service = builder.build();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let service = service.clone();
            tokio::spawn(async move {
                let _ = Builder::new(TokioExecutor::new()).serve_connection(TokioIo::new(socket), service).await;
            });
        }
    });
    let config = S3Config {
        bucket: "hubbub".into(),
        region: "auto".into(),
        endpoint: Some(format!("http://{address}")),
        access_key: "access".into(),
        secret_key: "secret-123".into(),
        direct,
    };
    (config, root)
}

#[tokio::test]
async fn cloud_bucket_through_the_server() {
    let (config, root) = s3(false).await;
    round_trip(&Server::with(|c| c.s3 = Some(config)).await).await;
    assert!(root.path().join("hubbub/photo").exists(), "the file has to be in the bucket");
}

#[tokio::test]
async fn cloud_bucket_with_direct_links() {
    let (config, _root) = s3(true).await;
    let server = Server::with(|c| c.s3 = Some(config)).await;
    let ann = server.user("ai_do").await;
    let ticket = begin(&ann, FileKind::File, "a.bin", "application/octet-stream", 4).await;
    assert!(ticket.url.contains("X-Amz-Signature"), "{}", ticket.url);
    // Changing a signed link to overwrite another file is refused by the storage.
    let forged = ticket.url.replace(&ticket.file_id.to_string(), &uuid::Uuid::nil().to_string());
    assert_eq!(Client::new().put(forged).body("hack").send().await.unwrap().status(), 403);
    round_trip(&server).await;
}

#[tokio::test]
async fn wrong_cloud_credentials_fail_cleanly() {
    let (mut config, _root) = s3(false).await;
    config.secret_key = "wrong".into();
    let server = Server::with(|c| c.s3 = Some(config)).await;
    let ann = server.user("ann_1").await;
    let ticket = begin(&ann, FileKind::File, "a.txt", "text/plain", 3).await;
    assert_eq!(push(&ann, &ticket, b"abc".to_vec()).await, 500);
}

#[tokio::test]
async fn uploads_are_verified_not_trusted() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let complete = |id: FileId| format!("/files/{id}/complete");

    let ticket = begin(&ann, FileKind::File, "a.txt", "text/plain", 10).await;
    assert_eq!(ann.fails(Method::POST, &complete(ticket.file_id), json!({})).await.0, 400, "nothing uploaded");
    assert_eq!(push(&ann, &ticket, vec![1; 9]).await, 400, "too short");
    assert_eq!(push(&ann, &ticket, vec![1; 11]).await, 400, "too long");
    assert_eq!(push(&lan, &ticket, vec![1; 10]).await, 404, "nobody else can write to it");
    let attach = |id: FileId| json!({ "client_id": uuid::Uuid::new_v4(), "files": [id] });
    let path = format!("/chats/{chat}/messages");
    assert_eq!(
        ann.fails(Method::POST, &path, attach(ticket.file_id)).await.0,
        400,
        "unfinished files cannot be sent"
    );
    assert_eq!(push(&ann, &ticket, vec![1; 10]).await, 204);
    ann.ok(Method::POST, &complete(ticket.file_id), json!({})).await;
    assert_eq!(push(&ann, &ticket, vec![2; 10]).await, 400, "finished files cannot be overwritten");
    assert_eq!(
        lan.fails(Method::POST, &path, attach(ticket.file_id)).await.0,
        400,
        "other people's files cannot be sent"
    );
    ann.ok(Method::POST, &path, attach(ticket.file_id)).await;

    let fake = begin(&ann, FileKind::Photo, "a.jpg", "image/jpeg", 9).await;
    push(&ann, &fake, b"<svg/>abc".to_vec()).await;
    let (_, error) = ann.fails(Method::POST, &complete(fake.file_id), json!({})).await;
    assert!(error.message.contains("as a file"), "{}", error.message);

    let huge = StartUpload {
        kind: FileKind::File,
        name: "a".into(),
        mime: "a/b".into(),
        size: limits::FILE_MAX_BYTES + 1,
        voice: None,
        secret: None,
    };
    let (status, error) = ann.fails(Method::POST, "/files", huge).await;
    assert_eq!((status, error.message.as_str()), (400, "Files can have 2 GB at most"));
}

#[tokio::test]
async fn large_files_arrive_in_parts() {
    const PART: usize = limits::PART_BYTES as usize;
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let content: Vec<u8> = (0..2 * PART + 500).map(|i| (i % 251) as u8).collect();
    let parts: Vec<Vec<u8>> = content.chunks(PART).map(<[u8]>::to_vec).collect();

    let ticket = begin(&ann, FileKind::File, "film.mkv", "video/x-matroska", content.len()).await;
    assert_eq!(ticket.part_bytes, Some(limits::PART_BYTES));
    let complete = format!("/files/{}/complete", ticket.file_id);
    assert_eq!(push_part(&ann, &ticket, 0, parts[0][1..].to_vec()).await, 400, "too short");
    assert_eq!(push_part(&ann, &ticket, 2, vec![1; 501]).await, 400, "too long");
    assert_eq!(push_part(&ann, &ticket, 3, vec![1]).await, 400, "there are only three");
    assert_eq!(push_part(&ann, &ticket, -1, vec![1]).await, 400);
    assert_eq!(push_part(&lan, &ticket, 0, vec![1]).await, 404, "nobody else can write to it");
    for number in [2, 0] {
        assert_eq!(push_part(&ann, &ticket, number, parts[number as usize].clone()).await, 204);
    }
    assert_eq!(ann.fails(Method::POST, &complete, json!({})).await.1.message, "Part of the file is missing");
    // The answer got lost, so the browser sends it once more.
    for _ in 0..2 {
        assert_eq!(push_part(&ann, &ticket, 1, parts[1].clone()).await, 204);
    }
    let file: FileInfo = ann.post(&complete, json!({})).await;
    let again: FileInfo = ann.post(&complete, json!({})).await;
    assert_eq!(file, again);
    send_files(&ann, chat, vec![file.id]).await;
    let path = format!("/files/{}", file.id);
    let received = lan.request(Method::GET, &path).send().await.unwrap().bytes().await.unwrap();
    assert!(received == content, "the parts are in the right order");
    assert_eq!(ann.fails(Method::DELETE, &path, json!({})).await.0, 403, "already sent");

    // Changed their mind half way.
    let ticket = begin(&ann, FileKind::File, "film.mkv", "video/x-matroska", content.len()).await;
    push_part(&ann, &ticket, 0, parts[0].clone()).await;
    let path = format!("/files/{}", ticket.file_id);
    assert_eq!(lan.fails(Method::DELETE, &path, json!({})).await.0, 404);
    ann.ok(Method::DELETE, &path, json!({})).await;
    assert_eq!(push_part(&ann, &ticket, 1, vec![1]).await, 404);

    let small = Server::with(|c| c.max_file = 5 * 1024 * 1024).await;
    let huge = StartUpload {
        kind: FileKind::File,
        name: "a".into(),
        mime: "a/b".into(),
        size: 6 * 1024 * 1024,
        voice: None,
        secret: None,
    };
    let (_, error) = small.user("ann_1").await.fails(Method::POST, "/files", huge).await;
    assert_eq!(error.message, "Files can have 5 MB at most");
}

#[tokio::test]
async fn voice_messages_know_how_they_sound() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let voice = Voice::new(4_200, &[0.1, 0.5, 0.9, 0.3]);
    let start = |kind, mime: &str, voice| StartUpload {
        kind,
        name: "voice.webm".into(),
        mime: mime.into(),
        size: 9,
        voice,
        secret: None,
    };

    let ticket: UploadTicket =
        ann.post("/files", start(FileKind::Voice, "audio/webm;codecs=opus", Some(voice.clone()))).await;
    push(&ann, &ticket, b"some webm".to_vec()).await;
    let file: FileInfo = ann.post(&format!("/files/{}/complete", ticket.file_id), json!({})).await;
    assert_eq!(
        (file.kind, file.mime.as_str(), file.voice.as_ref()),
        (FileKind::Voice, "audio/webm", Some(&voice))
    );

    let sent = send_files(&ann, chat, vec![file.id]).await;
    assert_eq!(sent.preview(), "Voice message");
    let page: MessagePage = lan.get(&format!("/chats/{chat}/messages")).await;
    assert_eq!(page.messages.last().unwrap().files[0].voice, Some(voice.clone()));
    let listed: Chat = lan.get(&format!("/chats/{chat}")).await;
    assert_eq!(listed.last_message.unwrap().words(), "Voice message");
    let shared: Vec<SharedFile> = lan.get(&format!("/chats/{chat}/files?kind=voice")).await;
    assert_eq!(shared[0].file.voice, Some(voice.clone()));

    let endless = Voice { millis: i32::MAX, ..voice.clone() };
    for wrong in [
        start(FileKind::Voice, "audio/webm", None),
        start(FileKind::Voice, "audio/webm", Some(endless)),
        start(FileKind::Voice, "text/html", Some(voice.clone())),
    ] {
        assert_eq!(ann.fails(Method::POST, "/files", wrong).await.0, 400);
    }
    // Other files have nothing to show for it.
    let ticket: UploadTicket = ann.post("/files", start(FileKind::File, "audio/webm", Some(voice))).await;
    push(&ann, &ticket, b"some webm".to_vec()).await;
    let file: FileInfo = ann.post(&format!("/files/{}/complete", ticket.file_id), json!({})).await;
    assert_eq!(file.voice, None);
}

#[tokio::test]
async fn risky_files_never_open_on_our_domain() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let page = upload(&ann, FileKind::File, "x.html", "text/html", b"<script>alert(1)</script>".to_vec()).await;
    let response = ann.request(Method::GET, &format!("/files/{}", page.id)).send().await.unwrap();
    let get = |name: &str| response.headers()[name].to_str().unwrap().to_owned();
    assert!(get("content-disposition").starts_with("attachment"));
    assert_eq!(get("x-content-type-options"), "nosniff");
    assert!(get("content-security-policy").contains("sandbox"));
}

#[tokio::test]
async fn video_can_be_seeked() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let video = upload(&ann, FileKind::File, "a.mp4", "video/mp4", (0..=255).cycle().take(5_000).collect()).await;
    let path = format!("/files/{}", video.id);
    let part = ann.request(Method::GET, &path).header("range", "bytes=1000-1003").send().await.unwrap();
    assert_eq!(part.status(), 206);
    assert_eq!(part.headers()["content-range"], "bytes 1000-1003/5000");
    assert_eq!(part.bytes().await.unwrap()[..], [232, 233, 234, 235]);
    let beyond = ann.request(Method::GET, &path).header("range", "bytes=5000-").send().await.unwrap();
    assert_eq!(beyond.status(), 416);
}

#[tokio::test]
async fn avatars() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let avatar = upload(&ann, FileKind::Avatar, "me.jpg", "image/jpeg", photo(600, 900)).await;
    let me: Me = ann.send(Method::PATCH, "/me", json!({ "avatar": avatar.id })).await;
    assert_eq!(me.user.avatar, Some(avatar.id));
    // Anyone who is signed in can see profile pictures.
    let seen = lan.request(Method::GET, &format!("/files/{}/thumb", avatar.id)).send().await.unwrap();
    assert_eq!(seen.status(), 200);
    assert_eq!(
        lan.fails(Method::PATCH, "/me", json!({ "avatar": avatar.id })).await.0,
        404,
        "other people's pictures cannot be taken"
    );
    let me: Me = ann.send(Method::PATCH, "/me", json!({ "remove_avatar": true })).await;
    assert_eq!(me.user.avatar, None);
}
