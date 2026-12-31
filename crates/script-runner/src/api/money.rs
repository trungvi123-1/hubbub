//! Amounts of money as whole numbers of the smallest unit: 5450 is $54.50, and 540000 is 540.000đ.

use hubbub_protocol::lang::Lang;

/// Units without cents.
fn is_whole(unit: &str) -> bool {
    matches!(unit, "đ" | "¥" | "₩")
}

pub fn write(amount: i64, unit: &str, lang: Lang) -> String {
    let (thousands, decimal) = match lang {
        Lang::En => (',', '.'),
        Lang::Vi => ('.', ','),
    };
    let size = amount.unsigned_abs();
    let (whole, cents) = if is_whole(unit) { (size, 0) } else { (size / 100, size % 100) };
    let digits = whole.to_string();
    let mut number = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            number.push(thousands);
        }
        number.push(c);
    }
    if cents > 0 {
        number.push_str(&format!("{decimal}{cents:02}"));
    }
    let sign = if amount < 0 { "-" } else { "" };
    if unit == "đ" { format!("{sign}{number}{unit}") } else { format!("{sign}{unit}{number}") }
}

/// Reads amounts the way people type them: `$54.50`, `20€`, `1,250`, `540k`, `1tr2`, `200.000đ`.
pub fn read(text: &str, lang: Lang) -> Option<(i64, &'static str)> {
    const UNITS: [(&str, &str); 15] = [
        ("vnđ", "đ"),
        ("vnd", "đ"),
        ("usd", "$"),
        ("eur", "€"),
        ("gbp", "£"),
        ("jpy", "¥"),
        ("krw", "₩"),
        ("₫", "đ"),
        ("đ", "đ"),
        ("$", "$"),
        ("€", "€"),
        ("£", "£"),
        ("¥", "¥"),
        ("₩", "₩"),
        ("₹", "₹"),
    ];
    // Words that also say how large the number is. The Vietnamese ones only make sense for đồng.
    const SCALES: [(&str, f64, bool); 6] = [
        ("triệu", 1e6, true),
        ("nghìn", 1e3, true),
        ("ngàn", 1e3, true),
        ("tr", 1e6, true),
        ("k", 1e3, false),
        ("m", 1e6, false),
    ];

    let text = text.trim().to_lowercase();
    let mut unit = None;
    let mut rest = text.as_str();
    for (written, symbol) in UNITS {
        if let Some(inner) = rest.strip_prefix(written).or_else(|| rest.strip_suffix(written)) {
            (unit, rest) = (Some(symbol), inner.trim());
            break;
        }
    }

    let mut value = None;
    for (word, scale, dong) in SCALES {
        let Some((head, tail)) = rest.split_once(word) else { continue };
        let head: f64 = head.trim().replace(',', ".").parse().ok()?;
        let tail = tail.trim();
        // "1tr2" is 1,200,000 and "1tr25" is 1,250,000.
        let extra = if tail.is_empty() {
            0.0
        } else {
            let digits: f64 = tail.bytes().all(|b| b.is_ascii_digit()).then(|| tail.parse().ok())??;
            digits / 10f64.powi(tail.len() as i32)
        };
        if dong {
            unit = unit.or(Some("đ"));
        }
        value = Some((head + extra) * scale);
        break;
    }
    let value = match value {
        Some(value) => value,
        None => plain(rest)?,
    };
    let unit = unit.unwrap_or(match lang {
        Lang::En => "",
        Lang::Vi => "đ",
    });
    let amount = if is_whole(unit) { value } else { value * 100.0 };
    (amount.is_finite() && (0.0..=1e15).contains(&amount)).then(|| (amount.round() as i64, unit))
}

/// A number with separators. Half the world writes 1,250.50 and the other half 1.250,50.
fn plain(text: &str) -> Option<f64> {
    let text = text.replace(' ', "");
    if !text.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b','))
        || !text.starts_with(|c: char| c.is_ascii_digit())
    {
        return None;
    }
    let is_mark = |c| matches!(c, '.' | ',');
    let marks: Vec<char> = text.chars().filter(|c| is_mark(*c)).collect();
    let last = text.rfind(is_mark);
    // The last mark separates the cents, unless it only groups thousands: "1,250" or "1.250.000".
    let cents_at = last.filter(|&at| {
        let mixed = marks.iter().any(|m| *m != marks[marks.len() - 1]);
        mixed || (marks.len() == 1 && text.len() - at - 1 != 3)
    });
    let digits: String = text
        .char_indices()
        .filter_map(|(i, c)| if Some(i) == cents_at { Some('.') } else { (!is_mark(c)).then_some(c) })
        .collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_amounts_the_way_people_type_them() {
        for (text, amount, unit) in [
            ("$54", 5_400, "$"),
            ("$54.50", 5_450, "$"),
            ("54,50€", 5_450, "€"),
            ("20 eur", 2_000, "€"),
            ("£1,250", 125_000, "£"),
            ("$1,250.5", 125_050, "$"),
            ("1.250,50€", 125_050, "€"),
            ("$1.2m", 120_000_000, "$"),
            ("90", 9_000, ""),
            ("540k", 54_000_000, ""),
            ("200.000đ", 200_000, "đ"),
            ("1tr2", 1_200_000, "đ"),
            ("1tr25", 1_250_000, "đ"),
            ("1,5tr", 1_500_000, "đ"),
            ("2 triệu", 2_000_000, "đ"),
            ("¥3000", 3_000, "¥"),
        ] {
            assert_eq!(read(text, Lang::En), Some((amount, unit)), "{text}");
        }
        assert_eq!(read("540k", Lang::Vi), Some((540_000, "đ")));
        assert_eq!(read("1.250.000", Lang::Vi), Some((1_250_000, "đ")));
        for text in ["", "abc", "k", "$", "trà sữa", "-50k", "12abc", ".5."] {
            assert_eq!(read(text, Lang::En), None, "{text}");
        }
    }

    #[test]
    fn writes_amounts_in_the_readers_style() {
        assert_eq!(write(5_450, "$", Lang::En), "$54.50");
        assert_eq!(write(5_400, "$", Lang::En), "$54");
        assert_eq!(write(-125_050, "€", Lang::Vi), "-€1.250,50");
        assert_eq!(write(1_250_000, "đ", Lang::Vi), "1.250.000đ");
        assert_eq!(write(1_250_000, "đ", Lang::En), "1,250,000đ");
        assert_eq!(write(9_000, "", Lang::En), "90");
    }
}
