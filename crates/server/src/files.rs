//! Uploads, downloads and who may see which file.

use std::ops::Range;

use axum::{
    Router,
    extract::{Path, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use hubbub_protocol::{
    ChatId, FileId, MessageId, UserId, Uuid,
    file::{FileInfo, FileKind, SharedFile, StartUpload, UploadTicket, Voice, whole_size},
    limits,
    secret::{SECRET_FILE_DAYS, SECRET_FILE_MAX},
};
use serde::Deserialize;
use sqlx::{FromRow, PgExecutor, types::Json as Sql};

use crate::{
    auth::Auth,
    chats::Access,
    error::{ApiError, ApiResult, Json},
    limiter, media,
    state::App,
};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/files", post(start))
        .route("/files/{id}/content", put(receive))
        .route("/files/{id}/complete", post(complete))
        .route("/files/{id}", get(download).delete(take_back))
        .route("/files/{id}/thumb", get(thumbnail))
        .route("/chats/{id}/files", get(shared))
}

#[derive(FromRow)]
struct FileRow {
    id: FileId,
    kind: String,
    name: String,
    mime: String,
    size: i64,
    width: Option<i32>,
    height: Option<i32>,
    storage_key: String,
    thumb_mime: Option<String>,
    ready: bool,
    voice: Option<Sql<Voice>>,
    upload: Option<String>,
}

/// The columns of a [`FileRow`], with the `files` table called `f`.
macro_rules! file_columns {
    () => {
        "f.id, f.kind, f.name, f.mime, f.size, f.width, f.height, f.storage_key, f.thumb_mime, f.ready, f.voice,
         f.upload"
    };
}

/// True for a file in the `files` table, called `f`, that nothing shows.
macro_rules! unused {
    () => {
        "(not exists (select 1 from message_files mf where mf.file_id = f.id)
          and not exists (select 1 from later_files lf where lf.file_id = f.id)
          and not exists (select 1 from users u where u.avatar_id = f.id)
          and not exists (select 1 from chats c where c.avatar_id = f.id))"
    };
}

impl FileRow {
    fn kind(&self) -> FileKind {
        FileKind::parse(&self.kind).unwrap_or(FileKind::File)
    }

    fn info(self) -> FileInfo {
        FileInfo {
            kind: self.kind(),
            id: self.id,
            name: self.name,
            mime: self.mime,
            size: self.size,
            width: self.width,
            height: self.height,
            voice: self.voice.map(|voice| voice.0),
        }
    }
}

// ---- Uploading ----

async fn start(State(app): State<App>, auth: Auth, Json(req): Json<StartUpload>) -> ApiResult<Json<UploadTicket>> {
    app.limiter.check(limiter::UPLOAD, auth.user)?;
    let max = if req.kind.is_image() { limits::PHOTO_MAX_BYTES } else { limits::FILE_MAX_BYTES };
    let max = max.min(app.config.max_file);
    if req.size <= 0 || req.size > max {
        return Err(ApiError::invalid(t!("Files can have {max} at most", max = whole_size(max))));
    }
    let voice = req.voice.filter(|_| req.kind == FileKind::Voice);
    if req.kind == FileKind::Voice
        && !(voice.as_ref().is_some_and(Voice::is_valid) && req.mime.starts_with("audio/"))
    {
        return Err(ApiError::invalid(t!("This is not a voice message")));
    }
    if let Some(chat) = req.secret {
        let mine: bool = sqlx::query_scalar(
            "select exists (select 1 from secret_chats where id = $1 and $2 in (from_session, to_session))",
        )
        .bind(chat)
        .bind(auth.session)
        .fetch_one(&app.db)
        .await?;
        if !mine || req.kind != FileKind::File || req.size > SECRET_FILE_MAX + 1024 {
            return Err(ApiError::invalid(t!("This file cannot be sent in a secret chat")));
        }
    }
    let id = Uuid::now_v7();
    // The key is random and never contains a file name or a username.
    let key = format!("{}/{id}", req.kind.as_str());
    let direct = app.storage.upload_url(&key).await?;
    let in_parts = direct.is_none() && parts_of(req.size) > 1;
    let upload = if in_parts { app.storage.begin_parts(&key).await? } else { None };
    sqlx::query(
        "insert into files (id, owner_id, kind, name, mime, size, storage_key, voice, upload, secret_chat)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(id)
    .bind(auth.user)
    .bind(req.kind.as_str())
    .bind(clean_file_name(&req.name))
    .bind(clean_mime(&req.mime))
    .bind(req.size)
    .bind(&key)
    .bind(voice.map(Sql))
    .bind(upload)
    .bind(req.secret)
    .execute(&app.db)
    .await?;
    Ok(Json(UploadTicket {
        file_id: id,
        url: direct.unwrap_or_else(|| format!("/api/files/{id}/content")),
        headers: Vec::new(),
        part_bytes: in_parts.then_some(limits::PART_BYTES),
    }))
}

fn parts_of(size: i64) -> i64 {
    (size + limits::PART_BYTES - 1) / limits::PART_BYTES
}

async fn own_file(app: &App, user: UserId, id: FileId) -> ApiResult<FileRow> {
    sqlx::query_as(concat!("select ", file_columns!(), " from files f where f.id = $1 and f.owner_id = $2"))
        .bind(id)
        .bind(user)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| ApiError::not_found(t!("This file was not found")))
}

#[derive(Deserialize)]
struct PartQuery {
    part: Option<i64>,
}

async fn receive(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<FileId>,
    Query(query): Query<PartQuery>,
    request: Request,
) -> ApiResult<StatusCode> {
    let file = own_file(&app, auth.user, id).await?;
    if file.ready {
        return Err(ApiError::invalid(t!("This file is already uploaded")));
    }
    let body = request.into_body().into_data_stream();
    let Some(number) = query.part else {
        app.storage.put_stream(&file.storage_key, body, file.size as u64).await?;
        return Ok(StatusCode::NO_CONTENT);
    };
    let count = parts_of(file.size);
    if count < 2 || !(0..count).contains(&number) {
        return Err(ApiError::invalid(t!("This part does not belong to the file")));
    }
    let expected = limits::PART_BYTES.min(file.size - number * limits::PART_BYTES) as u64;
    let (key, upload) = (&file.storage_key, file.upload.as_deref());
    let tag = app.storage.put_part(key, upload, number as u64, expected, body).await?;
    let noted = sqlx::query(
        "insert into file_parts (file_id, number, tag) select id, $2, $3 from files where id = $1
         on conflict (file_id, number) do update set tag = excluded.tag",
    )
    .bind(id)
    .bind(number as i32)
    .bind(tag)
    .execute(&app.db)
    .await?;
    if noted.rows_affected() == 0 {
        // Taken back while this part was on its way.
        app.storage.drop_parts(key, upload).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Puts the parts together, unless that has happened already and only the answer got lost.
async fn join(app: &App, file: &FileRow) -> ApiResult<()> {
    let tags: Vec<String> = sqlx::query_scalar("select tag from file_parts where file_id = $1 order by number")
        .bind(file.id)
        .fetch_all(&app.db)
        .await?;
    if tags.is_empty() || app.storage.size(&file.storage_key).await? == Some(file.size as u64) {
        return Ok(());
    }
    if tags.len() as i64 != parts_of(file.size) {
        return Err(ApiError::invalid(t!("Part of the file is missing")));
    }
    app.storage.join_parts(&file.storage_key, file.upload.as_deref(), tags).await
}

/// Takes back an upload that was not sent after all.
async fn take_back(State(app): State<App>, auth: Auth, Path(id): Path<FileId>) -> ApiResult<StatusCode> {
    let file = own_file(&app, auth.user, id).await?;
    let used: bool = sqlx::query_scalar(concat!("select not ", unused!(), " from files f where f.id = $1"))
        .bind(id)
        .fetch_one(&app.db)
        .await?;
    if used {
        return Err(ApiError::forbidden(t!("This file has been sent already. Delete the message instead")));
    }
    let upload = file.upload.as_deref().filter(|_| !file.ready);
    throw_away(&app, id, &file.storage_key, upload, file.thumb_mime.is_some()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A device says it is done uploading. The server checks for itself and does not take its word.
async fn complete(State(app): State<App>, auth: Auth, Path(id): Path<FileId>) -> ApiResult<Json<FileInfo>> {
    let mut file = own_file(&app, auth.user, id).await?;
    if file.ready {
        return Ok(Json(file.info()));
    }
    join(&app, &file).await?;
    let size = app
        .storage
        .size(&file.storage_key)
        .await?
        .ok_or_else(|| ApiError::invalid(t!("The file’s content has not arrived")))?;
    if size != file.size as u64 {
        let _ = app.storage.delete(&file.storage_key).await;
        return Err(ApiError::invalid(t!("The file’s size is not what was announced")));
    }

    if file.kind().is_image() {
        let kind = file.kind();
        let bytes = app.storage.read(&file.storage_key).await?;
        let prepared = tokio::task::spawn_blocking(move || media::prepare(&bytes, kind))
            .await
            .map_err(anyhow::Error::from)?
            .map_err(|media::Unreadable| {
                ApiError::invalid(t!("This picture could not be read. You can still send it as a file"))
            })?;
        app.storage.put(&thumb_key(&file.storage_key), prepared.thumb.0.into()).await?;
        if let Some((full, _)) = prepared.full {
            file.size = full.len() as i64;
            app.storage.put(&file.storage_key, full.into()).await?;
        }
        file.mime = prepared.mime.to_owned();
        file.width = Some(prepared.width as i32);
        file.height = Some(prepared.height as i32);
        file.thumb_mime = Some(prepared.thumb.1.to_owned());
    }
    sqlx::query(
        "update files set ready = true, size = $2, mime = $3, width = $4, height = $5, thumb_mime = $6 where id = $1",
    )
    .bind(id)
    .bind(file.size)
    .bind(&file.mime)
    .bind(file.width)
    .bind(file.height)
    .bind(&file.thumb_mime)
    .execute(&app.db)
    .await?;
    sqlx::query("delete from file_parts where file_id = $1").bind(id).execute(&app.db).await?;
    Ok(Json(file.info()))
}

fn thumb_key(key: &str) -> String {
    format!("{key}.thumb")
}

/// Whether these files belong to the sender, are fully uploaded and can be sent.
pub async fn check_attachable(db: impl PgExecutor<'_>, user: UserId, files: &[FileId]) -> ApiResult<()> {
    if files.is_empty() {
        return Ok(());
    }
    if files.len() > limits::FILES_PER_MESSAGE {
        return Err(ApiError::invalid(t!("Up to {max} files at a time", max = limits::FILES_PER_MESSAGE)));
    }
    let usable: i64 = sqlx::query_scalar(
        "select count(*) from files where id = any($1) and owner_id = $2 and ready and kind <> 'avatar'",
    )
    .bind(files)
    .bind(user)
    .fetch_one(db)
    .await?;
    if usable != files.len() as i64 {
        return Err(ApiError::invalid(t!("One of the files is not uploaded yet or is not yours")));
    }
    Ok(())
}

pub async fn own_avatar(app: &App, user: UserId, id: FileId) -> ApiResult<()> {
    let file = own_file(app, user, id).await?;
    if file.kind() != FileKind::Avatar || !file.ready {
        return Err(ApiError::invalid(t!("The picture is not uploaded yet")));
    }
    Ok(())
}

fn clean_file_name(name: &str) -> String {
    let name = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let name: String = name.chars().filter(|c| !c.is_control()).take(120).collect();
    let name = name.trim().trim_matches('.').trim();
    if name.is_empty() { "file".to_owned() } else { name.to_owned() }
}

fn clean_mime(mime: &str) -> &str {
    let mime = mime.split(';').next().unwrap_or_default().trim();
    let valid = mime.len() <= 100
        && mime.split_once('/').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
        && mime.bytes().all(|b| b.is_ascii_alphanumeric() || b"/.+-_".contains(&b));
    if valid { mime } else { "application/octet-stream" }
}

// ---- Downloading ----

/// The owner, members of the chats it was sent to, and anyone at all when it is a profile picture.
async fn visible_file(app: &App, user: UserId, id: FileId) -> ApiResult<FileRow> {
    sqlx::query_as(concat!(
        "select ",
        file_columns!(),
        " from files f where f.id = $1 and f.ready and (
            f.owner_id = $2 or f.kind = 'avatar' or exists (
                select 1 from message_files mf
                join messages m on m.id = mf.message_id
                join chat_members cm on cm.chat_id = m.chat_id and cm.user_id = $2
                where mf.file_id = f.id)
            or exists (select 1 from secret_chats s where s.id = f.secret_chat and $2 in (s.from_user, s.to_user)))"
    ))
    .bind(id)
    .bind(user)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found(t!("This file was not found")))
}

/// Only these types open right in the page. Everything else (HTML, SVG, PDF…) is always downloaded, so a file
/// from a stranger can never run code on our domain.
fn opens_inline(mime: &str) -> bool {
    matches!(
        mime,
        "image/jpeg"
            | "image/png"
            | "image/webp"
            | "image/gif"
            | "video/mp4"
            | "video/webm"
            | "audio/mpeg"
            | "audio/mp4"
            | "audio/ogg"
            | "audio/webm"
            | "audio/wav"
    )
}

fn disposition(mime: &str, name: &str) -> String {
    let kind = if opens_inline(mime) { "inline" } else { "attachment" };
    let mut encoded = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    format!("{kind}; filename*=UTF-8''{encoded}")
}

async fn download(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<FileId>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let file = visible_file(&app, auth.user, id).await?;
    serve(&app, &file.storage_key, &file.mime, &file.name, Some(file.size as u64), &headers).await
}

#[derive(Deserialize)]
struct ThumbQuery {
    /// Only when it was sent to this chat. The app asks this way for widgets.
    chat: Option<ChatId>,
}

async fn thumbnail(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<FileId>,
    Query(query): Query<ThumbQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let file = visible_file(&app, auth.user, id).await?;
    if let Some(chat) = query.chat {
        let (sent_here,): (bool,) = sqlx::query_as(
            "select exists(
                select 1 from message_files mf join messages m on m.id = mf.message_id
                where mf.file_id = $1 and m.chat_id = $2 and m.deleted_at is null)",
        )
        .bind(id)
        .bind(chat)
        .fetch_one(&app.db)
        .await?;
        if !sent_here {
            return Err(ApiError::not_found(t!("This file was not found")));
        }
    }
    let mime = file.thumb_mime.ok_or_else(|| ApiError::not_found(t!("This file has no preview")))?;
    let key = thumb_key(&file.storage_key);
    if query.chat.is_some() {
        // The app reads this one itself, which browsers do not allow with a picture from the bucket.
        return stream(&app, &key, &mime, &file.name, None, &headers).await;
    }
    serve(&app, &key, &mime, &file.name, None, &headers).await
}

async fn serve(
    app: &App,
    key: &str,
    mime: &str,
    name: &str,
    size: Option<u64>,
    headers: &HeaderMap,
) -> ApiResult<Response> {
    if let Some(url) = app.storage.download_url(key, mime, &disposition(mime, name)).await? {
        return Ok((
            StatusCode::FOUND,
            [(header::LOCATION, url), (header::CACHE_CONTROL, "private, max-age=600".to_owned())],
        )
            .into_response());
    }
    stream(app, key, mime, name, size, headers).await
}

async fn stream(
    app: &App,
    key: &str,
    mime: &str,
    name: &str,
    size: Option<u64>,
    headers: &HeaderMap,
) -> ApiResult<Response> {
    let asked = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    let range = match (asked, size) {
        (Some(text), Some(size)) => match parse_range(text, size) {
            Ok(range) => range,
            Err(()) => {
                return Ok((
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    [(header::CONTENT_RANGE, format!("bytes */{size}"))],
                )
                    .into_response());
            }
        },
        _ => None,
    };
    let partial = range.is_some();
    let file = app.storage.download(key, range).await?;

    let mut response = Response::builder()
        .status(if partial { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK })
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, file.range.end - file.range.start)
        .header(header::CONTENT_DISPOSITION, disposition(mime, name))
        .header(header::ACCEPT_RANGES, "bytes")
        // The content behind a file id never changes.
        .header(header::CACHE_CONTROL, "private, max-age=31536000, immutable")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox");
    if partial {
        response = response.header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{}", file.range.start, file.range.end - 1, file.size),
        );
    }
    response.body(file.body).map_err(|e| anyhow::Error::from(e).into())
}

/// Reads `Range: bytes=…`. `Ok(None)` sends the whole file, `Err` means the range lies outside it.
fn parse_range(text: &str, size: u64) -> Result<Option<Range<u64>>, ()> {
    let Some(spec) = text.strip_prefix("bytes=").filter(|s| !s.contains(',')) else { return Ok(None) };
    let Some((from, to)) = spec.trim().split_once('-') else { return Ok(None) };
    let range = match (from.trim(), to.trim()) {
        ("", "") => return Ok(None),
        ("", last) => {
            let Ok(last) = last.parse::<u64>() else { return Ok(None) };
            size.saturating_sub(last)..size
        }
        (from, "") => {
            let Ok(from) = from.parse() else { return Ok(None) };
            from..size
        }
        (from, to) => {
            let (Ok(from), Ok(to)) = (from.parse::<u64>(), to.parse::<u64>()) else { return Ok(None) };
            if to < from {
                return Ok(None);
            }
            from..to.saturating_add(1).min(size)
        }
    };
    if range.start >= range.end { Err(()) } else { Ok(Some(range)) }
}

#[derive(Deserialize)]
struct SharedQuery {
    kind: FileKind,
}

/// Photos or files shared in a chat, newest first.
async fn shared(
    State(app): State<App>,
    auth: Auth,
    Path(chat): Path<ChatId>,
    Query(query): Query<SharedQuery>,
) -> ApiResult<Json<Vec<SharedFile>>> {
    Access::load(&app.db, chat, auth.user).await?;
    #[derive(FromRow)]
    struct Row {
        #[sqlx(flatten)]
        file: FileRow,
        message_id: MessageId,
        seq: i64,
    }
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "select ",
        file_columns!(),
        ", m.id as message_id, m.seq
         from messages m join message_files mf on mf.message_id = m.id join files f on f.id = mf.file_id
         where m.chat_id = $1 and m.deleted_at is null and f.kind = $2
         order by m.seq desc, mf.position limit 90"
    ))
    .bind(chat)
    .bind(query.kind.as_str())
    .fetch_all(&app.db)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|row| SharedFile { file: row.file.info(), message_id: row.message_id, seq: row.seq })
            .collect(),
    ))
}

/// Deletes files nobody uses from the storage.
pub async fn sweep(app: &App) -> ApiResult<usize> {
    let orphans: Vec<(FileId, String, Option<String>, bool)> = sqlx::query_as(concat!(
        "select f.id, f.storage_key, case when not f.ready then f.upload end, f.thumb_mime is not null from files f
         where f.created_at < now() - case when f.secret_chat is null then interval '1 day' else make_interval(days => $1) end
           and ",
        unused!(),
        " limit 500"
    ))
    .bind(SECRET_FILE_DAYS)
    .fetch_all(&app.db)
    .await?;
    let removed = orphans.len();
    for (id, key, upload, has_thumb) in orphans {
        throw_away(app, id, &key, upload.as_deref(), has_thumb).await?;
    }
    Ok(removed)
}

async fn throw_away(app: &App, id: FileId, key: &str, upload: Option<&str>, has_thumb: bool) -> ApiResult<()> {
    // Delete from the storage first: if that fails, the row is still there for the next try.
    app.storage.drop_parts(key, upload).await;
    if has_thumb {
        app.storage.delete(&thumb_key(key)).await?;
    }
    app.storage.delete(key).await?;
    sqlx::query("delete from files where id = $1").bind(id).execute(&app.db).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-99", 1_000), Ok(Some(0..100)));
        assert_eq!(parse_range("bytes=900-", 1_000), Ok(Some(900..1_000)));
        assert_eq!(parse_range("bytes=-100", 1_000), Ok(Some(900..1_000)));
        assert_eq!(parse_range("bytes=-5000", 1_000), Ok(Some(0..1_000)));
        assert_eq!(parse_range("bytes=990-5000", 1_000), Ok(Some(990..1_000)));
        assert_eq!(parse_range("bytes=1000-", 1_000), Err(()));
        assert_eq!(parse_range("bytes=0-18446744073709551615", 10), Ok(Some(0..10)));
        for ignored in ["bytes=a-b", "items=0-1", "bytes=0-1,5-9", "bytes=5-1", "bytes=-"] {
            assert_eq!(parse_range(ignored, 1_000), Ok(None), "{ignored}");
        }
    }

    #[test]
    fn file_names_cannot_point_elsewhere() {
        assert_eq!(clean_file_name("../../etc/passwd"), "passwd");
        assert_eq!(clean_file_name("C:\\Users\\a\\Résumé.pdf"), "Résumé.pdf");
        assert_eq!(clean_file_name("a\r\nSet-Cookie: x"), "aSet-Cookie: x");
        assert_eq!(clean_file_name(".."), "file");
    }

    #[test]
    fn dangerous_types_are_always_downloaded() {
        for mime in ["text/html", "image/svg+xml", "application/pdf", "application/javascript"] {
            assert!(disposition(mime, "a").starts_with("attachment"), "{mime}");
        }
        assert_eq!(disposition("image/png", "é 1.png"), "inline; filename*=UTF-8''%C3%A9%201.png");
        assert_eq!(clean_mime("text/html\r\nX: y"), "application/octet-stream");
        assert_eq!(clean_mime("text/plain; charset=utf-8"), "text/plain");
    }
}
