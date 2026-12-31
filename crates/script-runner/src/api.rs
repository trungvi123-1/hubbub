//! The functions scripts can use.

mod money;

use std::{cell::Cell, rc::Rc};

use hubbub_protocol::{
    lang::Lang,
    plugin::{HostCall, Invocation},
};
use rhai::{Array, Dynamic, Engine, EvalAltResult, Map};
use serde_json::Value;

use crate::Host;

type Fallible<T> = Result<T, Box<EvalAltResult>>;

const DAY_MS: i64 = 86_400_000;

pub fn register(engine: &mut Engine, host: Host, input: &Invocation) {
    register_cards(engine);
    register_host(engine, host);
    register_random(engine, input.seed);
    register_formatting(engine, input.lang, input.now, i64::from(input.utc_offset) * 60_000);
}

fn block(kind: &str, fields: impl IntoIterator<Item = (&'static str, Dynamic)>) -> Map {
    let mut map = Map::new();
    map.insert("t".into(), kind.into());
    map.extend(fields.into_iter().map(|(k, v)| (k.into(), v)));
    map
}

fn item(fields: impl IntoIterator<Item = (&'static str, Dynamic)>) -> Map {
    fields.into_iter().map(|(k, v)| (k.into(), v)).collect()
}

fn number(value: &Dynamic) -> Dynamic {
    value.as_int().map_or_else(|_| value.clone(), |n| Dynamic::from_float(n as f64))
}

fn register_cards(engine: &mut Engine) {
    engine.register_fn("card", |title: &str, blocks: Array| {
        item([("title", title.into()), ("blocks", blocks.into())])
    });
    engine.register_fn("card", |blocks: Array| item([("blocks", blocks.into())]));

    engine.register_fn("text", |text: Dynamic| block("text", [("text", text.to_string().into())]));
    engine.register_fn("text", |text: Dynamic, tone: &str| {
        block("text", [("text", text.to_string().into()), ("tone", tone.into())])
    });
    engine.register_fn("divider", || block("divider", []));

    engine.register_fn("button", |id: Dynamic, label: Dynamic| {
        item([("id", id.to_string().into()), ("label", label.to_string().into())])
    });
    engine.register_fn("button", |id: Dynamic, label: Dynamic, tone: &str| {
        item([("id", id.to_string().into()), ("label", label.to_string().into()), ("tone", tone.into())])
    });
    engine.register_fn("buttons", |items: Array| block("buttons", [("items", items.into())]));

    engine.register_fn("meter", |label: &str, value: Dynamic, max: Dynamic| {
        block("meter", [("label", label.into()), ("value", number(&value)), ("max", number(&max))])
    });
    // A line that can be pressed, for polls.
    engine.register_fn(
        "meter",
        |id: Dynamic, label: &str, value: Dynamic, max: Dynamic, detail: Dynamic, active: bool| {
            block(
                "meter",
                [
                    ("id", id.to_string().into()),
                    ("label", label.into()),
                    ("value", number(&value)),
                    ("max", number(&max)),
                    ("detail", detail.to_string().into()),
                    ("active", active.into()),
                ],
            )
        },
    );

    engine.register_fn("grid", |columns: i64, cells: Array| {
        block("grid", [("columns", columns.into()), ("cells", cells.into())])
    });
    engine.register_fn("cell", |id: Dynamic, label: Dynamic| {
        item([("id", id.to_string().into()), ("label", label.to_string().into())])
    });
    engine.register_fn("cell", |id: Dynamic, label: Dynamic, tone: &str| {
        item([("id", id.to_string().into()), ("label", label.to_string().into()), ("tone", tone.into())])
    });

    engine.register_fn("check", |id: Dynamic, label: Dynamic, done: bool| {
        item([("id", id.to_string().into()), ("label", label.to_string().into()), ("done", done.into())])
    });
    engine.register_fn("checklist", |items: Array| block("checklist", [("items", items.into())]));

    engine.register_fn("input", |id: &str, placeholder: &str, button: &str| {
        block("input", [("id", id.into()), ("placeholder", placeholder.into()), ("button", button.into())])
    });

    engine.register_fn("fact", |label: Dynamic, value: Dynamic| {
        item([("label", label.to_string().into()), ("value", value.to_string().into())])
    });
    engine.register_fn("facts", |rows: Array| block("facts", [("rows", rows.into())]));
}

fn register_host(engine: &mut Engine, host: Host) {
    fn ask(host: &Host, call: HostCall) -> Fallible<Dynamic> {
        let value = host(call)?;
        rhai::serde::to_dynamic(value)
    }

    let h = host.clone();
    engine.register_fn("ai", move |prompt: &str| ask(&h, HostCall::Ai { prompt: prompt.into() }));

    let h = host.clone();
    engine
        .register_fn("history", move |limit: i64| ask(&h, HostCall::History { limit: limit.clamp(1, 50) as u32 }));

    let h = host.clone();
    engine.register_fn("load", move |key: &str| ask(&h, HostCall::Load { key: key.into() }));

    let h = host.clone();
    engine.register_fn("load", move |key: &str, default: Dynamic| -> Fallible<Dynamic> {
        let found = ask(&h, HostCall::Load { key: key.into() })?;
        Ok(if found.is_unit() { default } else { found })
    });

    let h = host.clone();
    engine.register_fn("save", move |key: &str, value: Dynamic| -> Fallible<()> {
        let value: Value = rhai::serde::from_dynamic(&value)?;
        h(HostCall::Save { key: key.into(), value })?;
        Ok(())
    });

    let h = host.clone();
    engine.register_fn("fetch", move |url: &str| ask(&h, HostCall::Fetch { url: url.into() }));

    let h = host.clone();
    engine.on_print(move |text| {
        let _ = h(HostCall::Log { text: text.into() });
    });
    engine.on_debug(move |text, _, position| {
        let _ = host(HostCall::Log { text: format!("{position:?} {text}") });
    });
}

/// SplitMix64: small, fast and the same for the same seed.
fn next(state: &Cell<u64>) -> u64 {
    state.set(state.get().wrapping_add(0x9e37_79b9_7f4a_7c15));
    let mut z = state.get();
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn between(state: &Cell<u64>, low: i64, high: i64) -> i64 {
    let (low, high) = (low.min(high), low.max(high));
    let span = (high as i128 - low as i128 + 1) as u128;
    (low as i128 + (next(state) as u128 % span) as i128) as i64
}

fn register_random(engine: &mut Engine, seed: i64) {
    let state = Rc::new(Cell::new(seed as u64));

    let s = state.clone();
    engine.register_fn("random", move |low: i64, high: i64| between(&s, low, high));

    let s = state.clone();
    engine.register_fn("pick", move |items: Array| -> Fallible<Dynamic> {
        match items.len() {
            0 => Err("pick() needs a list with at least one element".into()),
            n => Ok(items[between(&s, 0, n as i64 - 1) as usize].clone()),
        }
    });

    engine.register_fn("shuffle", move |mut items: Array| {
        for i in (1..items.len()).rev() {
            items.swap(i, between(&state, 0, i as i64) as usize);
        }
        items
    });
}

fn register_formatting(engine: &mut Engine, lang: Lang, now: i64, utc_offset_ms: i64) {
    // tr("Hello", #{ vi: "Xin chào" })
    engine.register_fn("tr", move |english: &str, others: Map| -> Dynamic {
        others.get(lang.code()).cloned().unwrap_or_else(|| english.into())
    });
    engine.register_fn("join", |items: Array, separator: &str| {
        items.iter().map(ToString::to_string).collect::<Vec<_>>().join(separator)
    });
    engine.register_fn("money", move |amount: i64, unit: &str| money::write(amount, unit, lang));
    // Gives () when the text is not an amount.
    engine.register_fn("parse_money", move |text: &str| {
        money::read(text, lang).map_or(Dynamic::UNIT, |(amount, unit)| {
            item([("amount", amount.into()), ("unit", unit.into())]).into()
        })
    });
    engine.register_fn("day", move |ms: i64| day(ms + utc_offset_ms, lang));
    engine.register_fn("day", move |date: &str| -> Fallible<String> { Ok(day(day_number(date)? * DAY_MS, lang)) });
    // Below zero when the date has passed.
    engine.register_fn("days_until", move |date: &str| -> Fallible<i64> {
        Ok(day_number(date)? - (now + utc_offset_ms).div_euclid(DAY_MS))
    });
    engine.register_fn("clock", move |ms: i64| {
        let minutes = (ms + utc_offset_ms).rem_euclid(DAY_MS) / 60_000;
        format!("{:02}:{:02}", minutes / 60, minutes % 60)
    });
}

fn day(local_ms: i64, lang: Lang) -> String {
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (y, m, d) = civil(local_ms);
    match lang {
        Lang::En => format!("{d} {} {y}", MONTHS[m as usize - 1]),
        Lang::Vi => format!("{d:02}/{m:02}/{y}"),
    }
}

/// The calendar date of a local time (Howard Hinnant's algorithm).
fn civil(local_ms: i64) -> (i64, i64, i64) {
    let z = local_ms.div_euclid(DAY_MS) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// The days from 1970-01-01 to a date like "2027-01-31", the way back from [`civil`]. In a year without a
/// February 29, that day counts as March 1.
fn day_number(date: &str) -> Fallible<i64> {
    let mut parts = date.trim().splitn(3, '-').map(|p| p.parse::<i64>().unwrap_or(-1));
    let (Some(y @ 1..=9_999), Some(m @ 1..=12), Some(d @ 1..=31)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(format!("“{date}” is not a date like 2027-01-31").into());
    };
    let y = if m <= 2 { y - 1 } else { y };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    Ok(era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_the_days_of_a_date() {
        for ms in [0, 951_782_400_000, 1_798_738_200_000, -86_400_000] {
            let (y, m, d) = civil(ms);
            assert_eq!(day_number(&format!("{y}-{m:02}-{d:02}")).unwrap(), ms.div_euclid(DAY_MS), "{y}-{m}-{d}");
        }
        assert_eq!(day_number("2027-02-29").unwrap(), day_number("2027-03-01").unwrap());
        for bad in ["", "soon", "2027", "2027-13-01", "2027-01-32", "2027-01-00", "-1-01-01", "12/31/2026"] {
            assert!(day_number(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn dates_follow_the_time_zone_and_the_language() {
        // 2026-12-31 17:30 UTC is already 2027 in Vietnam.
        let utc = 1_798_738_200_000;
        assert_eq!(day(utc, Lang::En), "31 Dec 2026");
        assert_eq!(day(utc + 7 * 3_600_000, Lang::En), "1 Jan 2027");
        assert_eq!(day(utc + 7 * 3_600_000, Lang::Vi), "01/01/2027");
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(951_782_400_000), (2000, 2, 29));
    }

    #[test]
    fn random_stays_in_range() {
        let state = Cell::new(7);
        for _ in 0..1_000 {
            assert!((1..=6).contains(&between(&state, 1, 6)));
        }
        assert_eq!(between(&state, 5, 5), 5);
        between(&state, i64::MIN, i64::MAX);
    }
}
