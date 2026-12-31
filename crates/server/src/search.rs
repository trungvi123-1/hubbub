//! Finds messages, with filters like Slack's: `from:@lan has:photo before:2026-12-01 invoice`.

use axum::{
    Router,
    extract::{Query, State},
    routing::get,
};
use chrono::NaiveDate;
use hubbub_protocol::{
    ChatId,
    chat::{Chat, ChatKind, Message, SearchHit},
    lang::{self, Lang},
    text::fold,
};
use serde::Deserialize;

use crate::{
    auth::Auth,
    chats,
    error::{ApiError, ApiResult, Json},
    limiter,
    messages::{MessageRow, select_messages},
    state::App,
};

pub fn routes() -> Router<App> {
    Router::new().route("/search", get(search))
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    chat: Option<ChatId>,
}

#[derive(Debug, Default, PartialEq)]
struct Filter {
    /// A `tsquery`: every word has to be there, half-typed words match too.
    words: String,
    from: Option<String>,
    has: Option<&'static str>,
    before: Option<NaiveDate>,
    after: Option<NaiveDate>,
}

impl Filter {
    fn parse(input: &str) -> Result<Self, String> {
        let mut filter = Self::default();
        let mut words = Vec::new();
        for token in input.split_whitespace() {
            let (key, value) = token.split_once(':').unwrap_or(("", token));
            // English names work in every language, the others next to them.
            match (fold(key).as_str(), value) {
                ("from" | "tu", name) if !name.is_empty() => {
                    filter.from = Some(name.trim_start_matches('@').to_lowercase());
                }
                ("has" | "co", what) => {
                    filter.has = Some(match fold(what).as_str() {
                        "photo" | "anh" => "photo",
                        "file" | "tep" => "file",
                        "link" | "lienket" => "link",
                        _ => {
                            return Err(t!(
                                "“{token}” means nothing here. Use has:photo, has:file or has:link",
                                token
                            ));
                        }
                    });
                }
                ("before" | "truoc", day) => filter.before = Some(parse_day(day, lang::current())?),
                ("after" | "sau", day) => filter.after = Some(parse_day(day, lang::current())?),
                _ => {
                    let clean: String =
                        fold(token).chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
                    words.extend(clean.split_whitespace().map(|w| format!("{w}:*")));
                }
            }
        }
        filter.words = words.join(" & ");
        Ok(filter)
    }

    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// In English 05/12 is May for some and December for others, so only the unmistakable form is accepted.
fn parse_day(text: &str, lang: Lang) -> Result<NaiveDate, String> {
    let formats: &[&str] = match lang {
        Lang::En => &["%Y-%m-%d"],
        Lang::Vi => &["%Y-%m-%d", "%d/%m/%Y", "%d-%m-%Y"],
    };
    formats
        .iter()
        .find_map(|format| NaiveDate::parse_from_str(text, format).ok())
        .ok_or_else(|| t!("“{text}” is not a date. Write it like 2026-12-31", text))
}

async fn search(
    State(app): State<App>,
    auth: Auth,
    Query(query): Query<SearchQuery>,
) -> ApiResult<Json<Vec<SearchHit>>> {
    app.limiter.check(limiter::SEARCH, auth.user)?;
    let filter = Filter::parse(&query.q).map_err(ApiError::invalid)?;
    if filter.is_empty() {
        return Ok(Json(Vec::new()));
    }
    let rows: Vec<MessageRow> = sqlx::query_as(select_messages!(
        "where m.deleted_at is null and m.kind <> 'system'
           and exists (select 1 from chat_members cm where cm.chat_id = m.chat_id and cm.user_id = $1)
           and ($2 = '' or to_tsvector('simple', m.search_text) @@ to_tsquery('simple', $2))
           and ($3::uuid is null or m.chat_id = $3)
           and ($4::text is null or u.username = $4
                -- A half-typed name, unless someone is really called that
                or (starts_with(u.username, $4) and not exists (select 1 from users x where x.username = $4)))
           and ($5::text is null
                or ($5 = 'link' and m.body ~* 'https?://')
                or exists (select 1 from message_files mf join files f on f.id = mf.file_id
                           where mf.message_id = m.id and f.kind = $5))
           and ($6::date is null or m.created_at < $6)
           and ($7::date is null or m.created_at >= $7)
         order by m.created_at desc limit 50"
    ))
    .bind(auth.user)
    .bind(&filter.words)
    .bind(query.chat)
    .bind(&filter.from)
    .bind(filter.has)
    .bind(filter.before)
    .bind(filter.after)
    .fetch_all(&app.db)
    .await?;

    let chats = chats::load_chats(&app.db, auth.user, chats::Which::All).await?;
    let find = |id| chats.iter().find(|c| c.id == id);
    let title = |chat: &Chat| match chat.space.and_then(|s| find(s.id)) {
        Some(space) => format!("{} ({})", chat.title, space.title),
        None => chat.title.clone(),
    };
    Ok(Json(
        rows.into_iter()
            .map(Message::from)
            .map(|message| {
                let chat = find(message.chat_id);
                SearchHit {
                    chat_title: chat.map(title).unwrap_or_default(),
                    chat_kind: chat.map_or(ChatKind::Direct, |c| c.kind),
                    message,
                }
            })
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_become_prefix_matches_without_accents() {
        assert_eq!(Filter::parse("Crème brûlée").unwrap().words, "creme:* & brulee:*");
        // Whatever means something in a tsquery must lose its meaning when people type it.
        assert_eq!(Filter::parse("a&b | !c <-> 'd'").unwrap().words, "a:* & b:* & c:* & d:*");
        assert!(Filter::parse("  ").unwrap().is_empty());
        assert!(Filter::parse("!!! ???").unwrap().is_empty());
    }

    #[test]
    fn filters_have_english_and_vietnamese_names() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 1);
        let filter = Filter::parse("từ:@Lan có:ảnh trước:2026-12-01 biển").unwrap();
        assert_eq!(filter, Filter::parse("from:@Lan has:photo before:2026-12-01 biển").unwrap());
        assert_eq!(
            filter,
            Filter {
                words: "bien:*".into(),
                from: Some("lan".into()),
                has: Some("photo"),
                before: day,
                after: None,
            }
        );
        assert_eq!(Filter::parse("after:2026-12-01").unwrap().after, day);
        assert_eq!(parse_day("01/12/2026", Lang::Vi).ok(), day);
        assert!(parse_day("01/12/2026", Lang::En).is_err(), "January or December?");
        assert!(Filter::parse("before:yesterday").is_err());
        assert!(Filter::parse("has:cats").is_err());
        // Web addresses have a colon but are not filters.
        assert_eq!(Filter::parse("https://example.com").unwrap().words, "https:* & example:* & com:*");
    }
}
