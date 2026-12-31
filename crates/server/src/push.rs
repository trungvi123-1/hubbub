//! Notifications for browsers where Hubbub is closed ("web push").
//!
//! Every browser maker runs a service that can wake up its browsers. It takes a small note for one of them, sealed so that
//! only this browser can read it (RFC 8291), and signed so that the service knows which server it comes from (RFC 8292).

use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use aws_lc_rs::{
    aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    agreement::{self, ECDH_P256, PrivateKey, UnparsedPublicKey},
    hkdf::{self, HKDF_SHA256, Salt},
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use axum::{
    Router,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    routing::{get, put},
};
use base64::prelude::*;
use chrono::Utc;
use futures_util::{StreamExt, stream};
use hubbub_protocol::{
    ChatId, MessageId, SessionId, UserId, Uuid,
    call::{Call, RING_SECONDS},
    chat::Message,
    lang::{self, Lang},
    limits,
    push::{PushKey, PushNote, Subscribe},
    secret::SecretId,
    text::ellipsize,
};
use serde_json::json;
use sqlx::{AssertSqlSafe, FromRow};
use url::Url;

use crate::{
    auth::Auth,
    error::{ApiError, ApiResult, Json},
    limiter, locale, messages,
    state::App,
    users,
    vault::Vault,
};

/// How long the services keep a note for a browser that is switched off.
const KEEP: Duration = Duration::from_secs(3 * 24 * 3_600);
/// How many notes are on their way at the same time, for one message.
const AT_ONCE: usize = 32;

pub fn routes() -> Router<App> {
    Router::new().route("/push/key", get(key)).route("/push", put(subscribe).delete(unsubscribe))
}

/// Signs what we send. The services remember the key, so it has to stay the same for as long as the master key does.
pub struct Signer {
    pair: EcdsaKeyPair,
    /// The public half, in the form that browsers want.
    public: String,
}

impl Signer {
    pub fn new(vault: &Vault) -> Result<Self> {
        // About one in four billion secrets is no key for this curve.
        let (secret, public) = (0..4)
            .find_map(|n| {
                let secret = vault.derive(&format!("push {n}"));
                let key = PrivateKey::from_private_key(&ECDH_P256, &secret).ok()?;
                Some((secret, key.compute_public_key().ok()?))
            })
            .context("cannot make a key for notifications")?;
        let pair = EcdsaKeyPair::from_private_key_and_public_key(
            &ECDSA_P256_SHA256_FIXED_SIGNING,
            &secret,
            public.as_ref(),
        )
        .map_err(|error| anyhow!("cannot make a key for notifications: {error}"))?;
        let public = BASE64_URL_SAFE_NO_PAD.encode(pair.public_key());
        Ok(Self { pair, public })
    }

    /// The `Authorization` header for a service. `contact` is whom it may turn to when something is wrong.
    fn authorize(&self, service: &Url, contact: &str) -> Result<String> {
        let claims = json!({
            "aud": service.origin().ascii_serialization(),
            "exp": Utc::now().timestamp() + 12 * 3_600,
            "sub": contact,
        });
        let encode = |bytes: &[u8]| BASE64_URL_SAFE_NO_PAD.encode(bytes);
        let text =
            format!("{}.{}", encode(br#"{"typ":"JWT","alg":"ES256"}"#), encode(claims.to_string().as_bytes()));
        let signature = self
            .pair
            .sign(&SystemRandom::new(), text.as_bytes())
            .map_err(|_| anyhow!("cannot sign a notification"))?;
        Ok(format!("vapid t={text}.{}, k={}", encode(signature.as_ref()), self.public))
    }
}

async fn key(State(app): State<App>, _: Auth) -> Json<PushKey> {
    Json(PushKey { key: app.push.public.clone() })
}

async fn subscribe(State(app): State<App>, auth: Auth, Json(req): Json<Subscribe>) -> ApiResult<StatusCode> {
    app.limiter.check(limiter::CREATE, auth.user)?;
    let endpoint = app.outbound.check(&req.endpoint)?;
    let decode = |text: &str| BASE64_URL_SAFE_NO_PAD.decode(text.trim_end_matches('=')).unwrap_or_default();
    let (p256dh, secret) = (decode(&req.keys.p256dh), decode(&req.keys.auth));
    if endpoint.as_str().len() > 2_000 || p256dh.len() != 65 || secret.len() != 16 {
        return Err(ApiError::invalid(t!("This browser cannot receive notifications")));
    }
    let mut tx = app.db.begin().await?;
    // Somebody else may have used this browser before.
    sqlx::query("delete from push_subscriptions where endpoint = $1 and session_id <> $2")
        .bind(endpoint.as_str())
        .bind(auth.session)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "insert into push_subscriptions (session_id, endpoint, p256dh, auth, lang) values ($1, $2, $3, $4, $5)
         on conflict (session_id) do update set endpoint = excluded.endpoint, p256dh = excluded.p256dh,
                                                auth = excluded.auth, lang = excluded.lang",
    )
    .bind(auth.session)
    .bind(endpoint.as_str())
    .bind(p256dh)
    .bind(secret)
    .bind(lang::current().code())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn unsubscribe(State(app): State<App>, auth: Auth) -> ApiResult<StatusCode> {
    sqlx::query("delete from push_subscriptions where session_id = $1")
        .bind(auth.session)
        .execute(&app.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(FromRow)]
struct Target {
    session_id: SessionId,
    endpoint: String,
    p256dh: Vec<u8>,
    auth: Vec<u8>,
    lang: String,
}

/// Every server hears about every message. The first one to take it off the list passes it on.
pub fn soon(app: &App, message: MessageId) {
    let app = app.clone();
    tokio::spawn(async move {
        // Whoever is looking at the chat has read it by then, and their phone stays quiet.
        tokio::time::sleep(app.config.push_after).await;
        let taken =
            sqlx::query("delete from push_queue where message_id = $1").bind(message).execute(&app.db).await;
        let result = match taken {
            Ok(done) if done.rows_affected() == 0 => return,
            Ok(_) => about(&app, message).await,
            Err(error) => Err(error.into()),
        };
        if let Err(error) = result {
            tracing::warn!(?error, "cannot send notifications");
        }
    });
}

/// Messages that a server took on and then stopped. What is older than ten minutes is not news any more.
pub async fn catch_up(app: &App) -> ApiResult<()> {
    let left: Vec<(MessageId, bool)> = sqlx::query_as(
        "delete from push_queue where created_at < now() - interval '30 seconds'
         returning message_id, created_at > now() - interval '10 minutes'",
    )
    .fetch_all(&app.db)
    .await?;
    for (message, fresh) in left {
        if fresh {
            about(app, message).await?;
        }
    }
    Ok(())
}

/// Tells everybody who has not read this message yet. Muted chats and very large groups only ring when somebody is
/// mentioned, and threads only for those who take part.
async fn about(app: &App, id: MessageId) -> ApiResult<()> {
    let targets: Vec<Target> = sqlx::query_as(
        "select p.session_id, p.endpoint, p.p256dh, p.auth, p.lang
         from messages m
         join chats c on c.id = m.chat_id
         join chat_members cm on cm.chat_id = m.chat_id and cm.user_id is distinct from m.sender_id
         -- Muting a space mutes all of its channels.
         left join chat_members sm on sm.chat_id = c.space_id and sm.user_id = cm.user_id
         cross join lateral (select cm.muted or coalesce(sm.muted, false) as muted) quiet
         join sessions s on s.user_id = cm.user_id and s.expires_at > now()
         join push_subscriptions p on p.session_id = s.id
         where m.id = $1 and m.deleted_at is null and case
             when m.thread_root is null and not quiet.muted and c.member_count <= $2 then cm.last_read_seq < m.seq
             else exists (select 1 from activity a
                          where a.message_id = m.id and a.user_id = cm.user_id and a.read_at is null
                            and (a.kind = 'mention' or not quiet.muted)) end",
    )
    .bind(id)
    .bind(limits::LOUD_MAX)
    .fetch_all(&app.db)
    .await?;
    if targets.is_empty() {
        return Ok(());
    }
    let message = messages::load(&mut *app.db.acquire().await?, None, id).await?;
    let group: Option<String> =
        sqlx::query_scalar("select full_title(c) from chats c where id = $1 and kind in ('group', 'channel')")
            .bind(message.chat_id)
            .fetch_optional(&app.db)
            .await?;
    let notes = Lang::ALL.map(|lang| (lang, locale::in_lang(lang, || note(&message, group.as_deref()))));
    send(app, targets, message.chat_id, KEEP, |lang| {
        notes.iter().find(|(l, _)| *l == lang).and_then(|(_, note)| note.clone())
    })
    .await;
    Ok(())
}

const SESSION_TARGETS: &str = "select p.session_id, p.endpoint, p.p256dh, p.auth, p.lang from push_subscriptions p
     join sessions s on s.id = p.session_id and s.expires_at > now() ";

/// A note to myself whose time has come.
pub fn remind(app: &App, user: UserId, message: &Message) {
    let (app, message) = (app.clone(), message.clone());
    tokio::spawn(async move {
        let sql = format!("{SESSION_TARGETS} where s.user_id = $1");
        let targets = match sqlx::query_as(AssertSqlSafe(sql)).bind(user).fetch_all(&app.db).await {
            Ok(targets) => targets,
            Err(error) => return tracing::warn!(%error, "cannot send a reminder"),
        };
        send(&app, targets, message.chat_id, KEEP, |lang| {
            locale::in_lang(lang, || {
                let title = t!("Reminder").to_owned();
                Some(PushNote { title, ..note(&message, None)? })
            })
        })
        .await;
    });
}

/// Somebody wants to start a secret chat.
pub fn invite(app: &App, chat: SecretId, from: UserId, to: UserId) {
    let app = app.clone();
    tokio::spawn(async move {
        let sql = format!("{SESSION_TARGETS} where s.user_id = $1");
        let targets = sqlx::query_as(AssertSqlSafe(sql)).bind(to).fetch_all(&app.db).await;
        secretly(&app, targets, chat, from, || t!("Invites you to a secret chat")).await;
    });
}

/// A sealed message waits for a device. What it says is a secret from the server too.
pub fn sealed(app: &App, message: Uuid, from: UserId, to: SessionId) {
    let app = app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(app.config.push_after).await;
        let waiting = sqlx::query_scalar("select chat_id from secret_messages where id = $1")
            .bind(message)
            .fetch_optional(&app.db)
            .await;
        let Ok(Some(chat)) = waiting else { return };
        let sql = format!("{SESSION_TARGETS} where s.id = $1");
        let targets = sqlx::query_as(AssertSqlSafe(sql)).bind(to).fetch_all(&app.db).await;
        secretly(&app, targets, chat, from, || t!("Secret message")).await;
    });
}

async fn secretly(
    app: &App,
    targets: sqlx::Result<Vec<Target>>,
    chat: SecretId,
    from: UserId,
    what: impl Fn() -> &'static str,
) {
    let (Ok(targets), Ok(user)) = (targets, users::load_user(app, from).await) else { return };
    send(app, targets, chat, KEEP, |lang| {
        Some(PushNote {
            title: user.display_name.clone(),
            body: locale::in_lang(lang, || what().to_owned()),
            tag: format!("secret-{chat}"),
            url: format!("/s/{chat}"),
            at: Utc::now().timestamp_millis(),
            rings: None,
        })
    })
    .await;
}

/// Somebody calls. Whoever has the app open hears it there.
pub fn ring(app: &App, call: &Call) {
    let Some(caller) = call.seats.first().map(|seat| seat.user.name.clone()) else { return };
    let (app, call) = (app.clone(), call.clone());
    tokio::spawn(async move {
        let targets = sqlx::query_as(
            "select p.session_id, p.endpoint, p.p256dh, p.auth, p.lang from chat_members m
             join sessions s on s.user_id = m.user_id and s.expires_at > now()
             join push_subscriptions p on p.session_id = s.id
             where m.chat_id = $1 and m.user_id <> $2 and not m.muted",
        )
        .bind(call.chat_id)
        .bind(call.started_by)
        .fetch_all(&app.db)
        .await;
        let targets: Vec<Target> = match targets {
            Ok(targets) => targets,
            Err(error) => return tracing::warn!(%error, "cannot ring closed browsers"),
        };
        let keep = Duration::from_secs(RING_SECONDS as u64);
        send(&app, targets, call.chat_id, keep, |lang| {
            Some(PushNote {
                title: caller.clone(),
                body: locale::in_lang(lang, || {
                    if call.video { t!("Incoming video call") } else { t!("Incoming call") }.to_owned()
                }),
                tag: format!("call-{}", call.chat_id),
                url: format!("/c/{}", call.chat_id),
                at: call.started_at,
                rings: Some(RING_SECONDS),
            })
        })
        .await;
    });
}

fn note(message: &Message, group: Option<&str>) -> Option<PushNote> {
    let name = &message.sender.as_ref()?.name;
    let title = match group {
        Some(chat) => t!("{name} in {chat}", name, chat),
        None => name.clone(),
    };
    let chat = message.chat_id;
    Some(PushNote {
        title: ellipsize(&title, 120),
        body: ellipsize(&message.preview(), 240),
        tag: chat.to_string(),
        url: match message.thread_root {
            Some(root) => format!("/c/{chat}/thread/{root}"),
            None => format!("/c/{chat}?message={}", message.seq),
        },
        at: message.created_at,
        rings: None,
    })
}

async fn send(
    app: &App,
    targets: Vec<Target>,
    topic: ChatId,
    keep: Duration,
    note: impl Fn(Lang) -> Option<PushNote>,
) {
    let jobs = targets.into_iter().filter_map(|target| {
        let note = note(Lang::from_code(&target.lang).unwrap_or_default())?;
        Some(async move {
            if let Err(error) = deliver(app, &target, topic, keep, &note).await {
                tracing::warn!(%error, session = %target.session_id, "a notification did not get through");
            }
        })
    });
    stream::iter(jobs).buffer_unordered(AT_ONCE).collect::<Vec<()>>().await;
}

async fn deliver(app: &App, target: &Target, topic: ChatId, keep: Duration, note: &PushNote) -> Result<()> {
    let endpoint: Url = target.endpoint.parse()?;
    let sealed = seal(
        &serde_json::to_vec(note)?,
        &target.p256dh,
        &target.auth,
        &PrivateKey::generate(&ECDH_P256).map_err(|_| anyhow!("no key"))?,
        rand::random(),
    )?;
    let contact = if app.config.is_https() {
        app.config.public_url.origin().ascii_serialization()
    } else {
        "mailto:hubbub@localhost".to_owned()
    };
    let headers = HeaderMap::from_iter([
        (header::AUTHORIZATION, app.push.authorize(&endpoint, &contact)?.parse()?),
        (header::CONTENT_ENCODING, "aes128gcm".parse()?),
        (header::CONTENT_TYPE, "application/octet-stream".parse()?),
        ("ttl".parse()?, keep.as_secs().into()),
        ("urgency".parse()?, "high".parse()?),
        // While a browser is switched off, only the latest note of every chat waits for it.
        ("topic".parse()?, BASE64_URL_SAFE_NO_PAD.encode(topic.as_bytes()).parse()?),
    ]);
    for wait in [5, 30, 0] {
        let sent = app.outbound.client().post(endpoint.clone()).headers(headers.clone()).body(sealed.clone());
        let status = match sent.timeout(Duration::from_secs(20)).send().await {
            Ok(response) => response.status(),
            Err(_) if wait > 0 => StatusCode::BAD_GATEWAY,
            Err(error) => return Err(error.without_url().into()),
        };
        match status.as_u16() {
            200..=299 => return Ok(()),
            // The browser is gone, or they took the permission back.
            404 | 410 => {
                sqlx::query("delete from push_subscriptions where session_id = $1 and endpoint = $2")
                    .bind(target.session_id)
                    .bind(&target.endpoint)
                    .execute(&app.db)
                    .await?;
                return Ok(());
            }
            429 | 500..=599 if wait > 0 => tokio::time::sleep(Duration::from_secs(wait)).await,
            status => return Err(anyhow!("the service of the browser answered with code {status}")),
        }
    }
    Ok(())
}

struct Bytes(usize);

impl hkdf::KeyType for Bytes {
    fn len(&self) -> usize {
        self.0
    }
}

/// Seals a note for the browser that owns `theirs`, as RFC 8291 describes. `ours` and `salt` are used only once.
fn seal(note: &[u8], theirs: &[u8], auth: &[u8], ours: &PrivateKey, salt: [u8; 16]) -> Result<Vec<u8>> {
    let failed = |_| anyhow!("cannot seal a notification");
    let public = ours.compute_public_key().map_err(failed)?;
    let mut secret = [0; 32];
    agreement::agree(ours, UnparsedPublicKey::new(&ECDH_P256, theirs), aws_lc_rs::error::Unspecified, |shared| {
        let info = [b"WebPush: info\0".as_slice(), theirs, public.as_ref()];
        Salt::new(HKDF_SHA256, auth).extract(shared).expand(&info, HKDF_SHA256)?.fill(&mut secret)
    })
    .map_err(failed)?;

    let seed = Salt::new(HKDF_SHA256, &salt).extract(&secret);
    let (mut key, mut nonce) = ([0; 16], [0; 12]);
    let grow = |label: &[u8], into: &mut [u8]| seed.expand(&[label], Bytes(into.len()))?.fill(into);
    grow(b"Content-Encoding: aes128gcm\0", &mut key).map_err(failed)?;
    grow(b"Content-Encoding: nonce\0", &mut nonce).map_err(failed)?;

    let mut body = note.to_vec();
    // Marks the last piece. There is only one.
    body.push(2);
    LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &key).map_err(failed)?)
        .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut body)
        .map_err(failed)?;
    Ok([salt.as_slice(), &4096u32.to_be_bytes(), &[public.as_ref().len() as u8], public.as_ref(), &body].concat())
}

#[cfg(test)]
mod tests {
    use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey as Verifier};

    use super::*;

    fn bytes(text: &str) -> Vec<u8> {
        BASE64_URL_SAFE_NO_PAD.decode(text).unwrap()
    }

    /// The example at the end of RFC 8291.
    #[test]
    fn seals_like_the_standard() {
        let ours = PrivateKey::from_private_key(&ECDH_P256, &bytes("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw"))
            .unwrap();
        let sealed = seal(
            b"When I grow up, I want to be a watermelon",
            &bytes("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"),
            &bytes("BTBZMqHH6r4Tts7J_aSIgg"),
            &ours,
            bytes("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap(),
        )
        .unwrap();
        assert_eq!(
            BASE64_URL_SAFE_NO_PAD.encode(sealed),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
    }

    #[test]
    fn every_server_signs_with_the_same_key() {
        let signer = Signer::new(&Vault::new(&[7; 32])).unwrap();
        assert_eq!(signer.public, Signer::new(&Vault::new(&[7; 32])).unwrap().public);
        assert_ne!(signer.public, Signer::new(&Vault::new(&[8; 32])).unwrap().public);

        let service = "https://push.example.com/some/browser".parse().unwrap();
        let header = signer.authorize(&service, "https://chat.example.com").unwrap();
        let (token, key) = header.strip_prefix("vapid t=").unwrap().split_once(", k=").unwrap();
        let (text, signature) = token.rsplit_once('.').unwrap();
        Verifier::new(&ECDSA_P256_SHA256_FIXED, bytes(key)).verify(text.as_bytes(), &bytes(signature)).unwrap();
        let claims: serde_json::Value = serde_json::from_slice(&bytes(text.split_once('.').unwrap().1)).unwrap();
        assert_eq!(
            (claims["aud"].as_str(), claims["sub"].as_str()),
            (Some("https://push.example.com"), Some("https://chat.example.com"))
        );
    }
}
