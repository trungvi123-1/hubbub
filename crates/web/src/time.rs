//! Dates and times, worded the way people say them.

use hubbub_protocol::{Millis, lang::Lang};

use crate::dom;

const DAY: i64 = 86_400_000;

fn weekday(day: usize) -> &'static str {
    match day {
        0 => t!("Monday"),
        1 => t!("Tuesday"),
        2 => t!("Wednesday"),
        3 => t!("Thursday"),
        4 => t!("Friday"),
        5 => t!("Saturday"),
        _ => t!("Sunday"),
    }
}

fn short_weekday(day: usize) -> &'static str {
    match day {
        0 => t!("Mon"),
        1 => t!("Tue"),
        2 => t!("Wed"),
        3 => t!("Thu"),
        4 => t!("Fri"),
        5 => t!("Sat"),
        _ => t!("Sun"),
    }
}

fn month_name(month: u8) -> &'static str {
    match month {
        1 => t!("January"),
        2 => t!("February"),
        3 => t!("March"),
        4 => t!("April"),
        5 => t!("May"),
        6 => t!("June"),
        7 => t!("July"),
        8 => t!("August"),
        9 => t!("September"),
        10 => t!("October"),
        11 => t!("November"),
        _ => t!("December"),
    }
}

/// A moment on the clock on the wall where the person is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Local {
    /// Days since 1970-01-01.
    day: i64,
    year: i64,
    month: u8,
    date: u8,
    hour: u8,
    minute: u8,
}

/// How to write it: the app's language, and whether this device uses AM and PM.
#[derive(Debug, Clone, Copy)]
struct Style {
    lang: Lang,
    twelve_hours: bool,
}

impl Local {
    fn new(at: Millis, offset_minutes: i32) -> Self {
        let shifted = at + i64::from(offset_minutes) * 60_000;
        let day = shifted.div_euclid(DAY);
        let minutes = shifted.rem_euclid(DAY) / 60_000;
        // Howard Hinnant's algorithm from days to a calendar date.
        let z = day + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        Self {
            day,
            year: yoe + era * 400 + i64::from(month <= 2),
            month: month as u8,
            date: (doy - (153 * mp + 2) / 5 + 1) as u8,
            hour: (minutes / 60) as u8,
            minute: (minutes % 60) as u8,
        }
    }

    fn clock(self, style: Style) -> String {
        write_clock(self.hour, self.minute, style)
    }

    /// 1970-01-01 was a Thursday.
    fn weekday(self) -> usize {
        (self.day + 3).rem_euclid(7) as usize
    }

    /// `November 25, 2025`
    fn long_date(self) -> String {
        t!("{month} {date}, {year}", month = month_name(self.month), date = self.date, year = self.year)
    }

    fn day_label(self, today: Self) -> String {
        match today.day - self.day {
            0 => t!("Today").into(),
            1 => t!("Yesterday").into(),
            _ if self.year == today.year => t!(
                "{weekday}, {month} {date}",
                weekday = weekday(self.weekday()),
                month = month_name(self.month),
                date = self.date
            ),
            _ => self.long_date(),
        }
    }

    fn short(self, today: Self, style: Style) -> String {
        match (today.day - self.day, style.lang) {
            (0, _) => self.clock(style),
            (1..=6, _) => short_weekday(self.weekday()).into(),
            (_, Lang::En) => {
                let month: String = month_name(self.month).chars().take(3).collect();
                if self.year == today.year {
                    format!("{month} {}", self.date)
                } else {
                    format!("{month} {}", self.year)
                }
            }
            (_, Lang::Vi) if self.year == today.year => format!("{}/{}", self.date, self.month),
            (_, Lang::Vi) => format!("{}/{}/{:02}", self.date, self.month, self.year % 100),
        }
    }

    fn full(self, style: Style) -> String {
        t!(
            "{time}, {weekday}, {date}",
            time = self.clock(style),
            weekday = weekday(self.weekday()),
            date = self.long_date()
        )
    }

    fn ahead(self, now: Self, style: Style) -> String {
        let time = self.clock(style);
        match self.day - now.day {
            0 => t!("Today at {time}", time),
            1 => t!("Tomorrow at {time}", time),
            2..=6 => t!("{weekday} at {time}", weekday = weekday(self.weekday()), time),
            _ => self.full(style),
        }
    }

    fn since(self, now: Self, elapsed: i64, style: Style) -> String {
        let time = || self.clock(style);
        match elapsed / 60_000 {
            ..=0 => t!("just now").into(),
            m @ 1..=59 => tn!(m, "1 minute ago", "{n} minutes ago"),
            m if m < 6 * 60 => tn!(m / 60, "1 hour ago", "{n} hours ago"),
            _ => match now.day - self.day {
                0 => t!("at {time}", time = time()),
                1 => t!("yesterday at {time}", time = time()),
                2..=6 => t!("{weekday} at {time}", weekday = weekday(self.weekday()), time = time()),
                _ => t!("on {date}", date = self.long_date()),
            },
        }
    }
}

fn write_clock(hour: u8, minute: u8, style: Style) -> String {
    if style.twelve_hours {
        let half = if hour < 12 { "AM" } else { "PM" };
        return format!("{}:{minute:02} {half}", (hour + 11) % 12 + 1);
    }
    format!("{hour:02}:{minute:02}")
}

/// Good moments for a message that is meant for later: what to call them, the day, and the hour.
fn picks(now: Local) -> Vec<(&'static str, i64, i64)> {
    let mut list = Vec::new();
    // Not when the evening is about to begin anyway.
    if now.hour < 18 {
        list.push((t!("This evening"), now.day, 20));
    }
    list.push((t!("Tomorrow morning"), now.day + 1, 8));
    let monday = now.day + 7 - now.weekday() as i64;
    if monday > now.day + 1 {
        list.push((t!("Monday morning"), monday, 8));
    }
    list
}

fn local(at: Millis) -> Local {
    Local::new(at, dom::utc_offset(at))
}

fn style() -> Style {
    let lang = hubbub_protocol::lang::current();
    Style { lang, twelve_hours: lang == Lang::En && dom::uses_twelve_hours() }
}

/// `10:32`, or `10:32 AM` where people write it that way.
pub fn clock(at: Millis) -> String {
    local(at).clock(style())
}

/// The same for something that happens every day, in minutes after midnight.
pub fn at_minute(minute: i16) -> String {
    write_clock((minute / 60) as u8, (minute % 60) as u8, style())
}

/// Short and long names of the days, Monday first.
pub fn weekdays() -> [(&'static str, &'static str); 7] {
    std::array::from_fn(|day| (short_weekday(day), weekday(day)))
}

/// `Every day`, `Monday to Friday` or `Mon, Wed`, from one bit for every day.
pub fn days(bits: i16) -> String {
    match bits {
        0b111_1111 => t!("Every day").into(),
        0b001_1111 => t!("Monday to Friday").into(),
        _ => (0..7).filter(|day| bits >> day & 1 == 1).map(short_weekday).collect::<Vec<_>>().join(", "),
    }
}

/// The way fields for a time write it: `07:30`
pub fn to_time_field(minute: i16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

pub fn from_time_field(value: &str) -> Option<i16> {
    let (hour, minute) = value.split_once(':')?;
    // Some browsers add the seconds.
    let (hour, minute): (i16, i16) = (hour.parse().ok()?, minute.get(..2)?.parse().ok()?);
    ((0..24).contains(&hour) && (0..60).contains(&minute)).then_some(hour * 60 + minute)
}

/// The day, to tell whether two messages are from the same one.
pub fn day(at: Millis) -> i64 {
    local(at).day
}

/// Today as `2026-12-31`, the way date fields write it.
pub fn today() -> String {
    let Local { year, month, date, .. } = local(dom::now());
    format!("{year:04}-{month:02}-{date:02}")
}

/// `Today`, `Monday, December 28`
pub fn day_label(at: Millis) -> String {
    local(at).day_label(local(dom::now()))
}

/// As short as possible, for the right edge of the chat list.
pub fn short(at: Millis) -> String {
    local(at).short(local(dom::now()), style())
}

pub fn full(at: Millis) -> String {
    local(at).full(style())
}

/// `5 minutes ago`
pub fn since(at: Millis) -> String {
    let now = dom::now();
    local(at).since(local(now), now - at, style())
}

/// `Tomorrow at 08:00`, for something that is still to come.
pub fn ahead(at: Millis) -> String {
    local(at).ahead(local(dom::now()), style())
}

/// Good moments for a message that is meant for later.
pub fn later_picks() -> Vec<(&'static str, Millis)> {
    let now = dom::now();
    let moment = |day: i64, hour: i64| {
        let wall = day * DAY + hour * 3_600_000;
        let offset = |at| i64::from(dom::utc_offset(at)) * 60_000;
        // The clocks may change between now and then.
        wall - offset(wall - offset(wall))
    };
    let mut list = vec![(t!("In 1 hour"), now + 3_600_000)];
    list.extend(picks(local(now)).into_iter().map(|(name, day, hour)| (name, moment(day, hour))));
    list
}

/// The way fields for a date and a time write it: `2026-12-31T20:00`
pub fn to_field(at: Millis) -> String {
    let Local { year, month, date, hour, minute, .. } = local(at);
    format!("{year:04}-{month:02}-{date:02}T{hour:02}:{minute:02}")
}

pub fn from_field(value: &str) -> Option<Millis> {
    let at = js_sys::Date::new(&value.into()).get_time();
    at.is_finite().then_some(at as Millis)
}

pub fn last_seen(online: bool, at: Option<Millis>) -> String {
    match (online, at) {
        (true, _) => t!("Online").into(),
        (_, Some(at)) => t!("Last seen {when}", when = since(at)),
        _ => t!("Offline").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::use_lang;

    /// 10:32 on 30 December 2026, a Wednesday, in Vietnam.
    const NOW: i64 = 1_798_601_520_000;
    const EN: Style = Style { lang: Lang::En, twelve_hours: false };
    const VI: Style = Style { lang: Lang::Vi, twelve_hours: false };

    #[test]
    fn times_and_days_of_the_week_survive_a_form() {
        for minute in [0, 450, 1_439] {
            assert_eq!(from_time_field(&to_time_field(minute)), Some(minute));
        }
        assert_eq!(from_time_field("07:30:00"), Some(450));
        for wrong in ["", "7", "24:00", "12:60", "12:5", "ab:cd"] {
            assert_eq!(from_time_field(wrong), None, "{wrong}");
        }
        assert_eq!((days(0b111_1111).as_str(), days(0b000_0101).as_str()), ("Every day", "Mon, Wed"));
    }

    fn at(offset_ms: i64) -> Local {
        Local::new(NOW + offset_ms, 420)
    }

    #[test]
    fn offers_good_moments_for_later() {
        use_lang(Lang::En);
        let names = |offset| picks(at(offset)).into_iter().map(|(name, ..)| name).collect::<Vec<_>>();
        // Wednesday morning, Wednesday evening, Sunday morning
        assert_eq!(names(0), ["This evening", "Tomorrow morning", "Monday morning"]);
        assert_eq!(names(8 * 3_600_000), ["Tomorrow morning", "Monday morning"]);
        assert_eq!(names(4 * DAY), ["This evening", "Tomorrow morning"]);
        let ahead = |offset| at(offset).ahead(at(0), EN);
        assert_eq!(ahead(3_600_000), "Today at 11:32");
        assert_eq!(ahead(DAY), "Tomorrow at 10:32");
        assert_eq!(ahead(3 * DAY), "Saturday at 10:32");
        assert_eq!(ahead(9 * DAY), "10:32, Friday, January 8, 2027");
    }

    #[test]
    fn reads_the_wall_clock() {
        let now = at(0);
        assert_eq!((now.year, now.month, now.date, now.hour, now.minute), (2026, 12, 30, 10, 32));
        assert_eq!(now.full(EN), "10:32, Wednesday, December 30, 2026");
        // At that same moment it is still the evening before in New York.
        assert_eq!(Local::new(NOW, -300).full(EN), "22:32, Tuesday, December 29, 2026");
        // A leap day.
        assert_eq!(Local::new(1_709_164_800_000, 0).full(EN), "00:00, Thursday, February 29, 2024");
    }

    #[test]
    fn twelve_hour_clocks() {
        let style = Style { twelve_hours: true, ..EN };
        let time = |hour, minute| Local { hour, minute, ..at(0) }.clock(style);
        assert_eq!(
            [time(0, 5), time(9, 30), time(12, 0), time(23, 59)],
            ["12:05 AM", "9:30 AM", "12:00 PM", "11:59 PM"]
        );
    }

    #[test]
    fn labels_days_the_way_people_say_them() {
        let now = at(0);
        assert_eq!(at(-3_600_000).day_label(now), "Today");
        assert_eq!(at(-DAY).day_label(now), "Yesterday");
        assert_eq!(at(-2 * DAY).day_label(now), "Monday, December 28");
        assert_eq!(at(-400 * DAY).day_label(now), "November 25, 2025");

        assert_eq!(at(-3_600_000).short(now, EN), "09:32");
        assert_eq!(at(-2 * DAY).short(now, EN), "Mon");
        assert_eq!(at(-30 * DAY).short(now, EN), "Nov 30");
        assert_eq!(at(-400 * DAY).short(now, EN), "Nov 2025");
    }

    #[test]
    fn says_how_long_ago() {
        let now = at(0);
        let since = |ms: i64| at(-ms).since(now, ms, EN);
        assert_eq!(since(20_000), "just now");
        assert_eq!(since(60_000), "1 minute ago");
        assert_eq!(since(5 * 60_000), "5 minutes ago");
        assert_eq!(since(3 * 3_600_000), "3 hours ago");
        assert_eq!(since(8 * 3_600_000), "at 02:32");
        assert_eq!(since(DAY), "yesterday at 10:32");
        assert_eq!(since(3 * DAY), "Sunday at 10:32");
        assert_eq!(since(40 * DAY), "on November 20, 2026");
    }

    #[test]
    fn vietnamese_has_its_own_order() {
        use_lang(Lang::Vi);
        let now = at(0);
        assert_eq!(now.full(VI), "10:32, Thứ Tư, 30 tháng 12, 2026");
        assert_eq!(at(-2 * DAY).day_label(now), "Thứ Hai, 28 tháng 12");
        assert_eq!(at(-400 * DAY).day_label(now), "25 tháng 11, 2025");
        assert_eq!(at(-2 * DAY).short(now, VI), "Th 2");
        assert_eq!(at(-30 * DAY).short(now, VI), "30/11");
        assert_eq!(at(-400 * DAY).short(now, VI), "25/11/25");
        assert_eq!(at(-300_000).since(now, 300_000, VI), "5 phút trước");
        assert_eq!(at(-DAY).since(now, DAY, VI), "hôm qua lúc 10:32");
    }
}
