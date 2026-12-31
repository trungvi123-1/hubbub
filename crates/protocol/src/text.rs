//! Text handling used on both sides: folding accents, finding `@mentions`, checking usernames.

use crate::limits;

/// Lowercase without accents, so typing "chao buoi sang" finds "Chào buổi sáng" and "cafe" finds "Café".
pub fn fold(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars().flat_map(char::to_lowercase) {
        match c {
            // Combining marks: macOS and some input methods split "à" into "a" plus an accent.
            '\u{0300}'..='\u{036f}' => {}
            'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ' | 'ẩ' | 'ẫ'
            | 'ậ' | 'ä' | 'å' => out.push('a'),
            'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' | 'ë' => {
                out.push('e')
            }
            'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' | 'î' | 'ï' => out.push('i'),
            'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ' | 'ở' | 'ỡ'
            | 'ợ' | 'ö' => out.push('o'),
            'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' | 'û' | 'ü' => {
                out.push('u')
            }
            'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' | 'ÿ' => out.push('y'),
            'đ' => out.push('d'),
            'ñ' => out.push('n'),
            'ç' => out.push('c'),
            other => out.push(other),
        }
    }
    out
}

/// Usernames and public chat handles: lowercase ASCII letters, digits and `_`, starting with a letter.
pub fn valid_username(name: &str) -> bool {
    (limits::USERNAME_MIN..=limits::USERNAME_MAX).contains(&name.len())
        && name.as_bytes()[0].is_ascii_lowercase()
        && name.bytes().all(is_username_byte)
}

/// A username made from a name: `Nguyễn Thị Lan` → `nguyenthilan`. Can be too short to be valid.
pub fn suggest_username(name: &str) -> String {
    fold(name)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .skip_while(char::is_ascii_digit)
        .take(limits::USERNAME_MAX)
        .collect()
}

fn is_username_byte(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'
}

/// The `@name` that starts at `at` (the position of the `@`), if there is one.
pub(crate) fn mention_at(text: &str, at: usize) -> Option<&str> {
    let bytes = text.as_bytes();
    let start = at + 1;
    let len = bytes[start..].iter().take_while(|b| is_username_byte(b.to_ascii_lowercase())).count();
    let name = &text[start..start + len];
    let follows_word =
        text[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || matches!(c, '@' | '/' | '.' | '_'));
    (!follows_word && valid_username(&name.to_ascii_lowercase())).then_some(name)
}

/// Everyone mentioned, once each, in lowercase.
pub fn mentions(text: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for (at, _) in text.match_indices('@') {
        if let Some(name) = mention_at(text, at) {
            let name = name.to_ascii_lowercase();
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// Cut to fit one line, with "…" when something was cut.
pub fn ellipsize(text: &str, max: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let mut cut: String = flat.chars().take(max.saturating_sub(1)).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

/// The letters that stand in for a picture: the first and last word of a name.
pub fn initials(name: &str) -> String {
    let mut words = name.split_whitespace().filter_map(|w| w.chars().find(|c| c.is_alphanumeric()));
    let first = words.next();
    let last = words.next_back();
    first.into_iter().chain(last).flat_map(char::to_uppercase).collect()
}

/// Family names that say a name is Vietnamese, without accents.
const VIETNAMESE_FAMILIES: &[&str] = &[
    "nguyen", "tran", "le", "pham", "hoang", "huynh", "phan", "vu", "vo", "dang", "bui", "do", "ho", "ngo",
    "duong", "ly", "dinh", "trinh", "luong", "truong", "dao", "doan", "ta", "thai", "tong", "quach", "kieu",
    "mac",
];

/// What friends would call someone. Vietnamese names end with the given name ("Nguyễn Thị Lan" is Lan), most
/// others start with it ("Ann Lee" is Ann).
pub fn given_name(name: &str) -> &str {
    let mut words = name.split_whitespace();
    let Some(first) = words.next() else { return name };
    match words.next_back() {
        Some(last) if VIETNAMESE_FAMILIES.contains(&fold(first).as_str()) => last,
        _ => first,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_vietnamese_in_both_encodings() {
        assert_eq!(fold("Chào buổi sáng, Đà Nẵng!"), "chao buoi sang, da nang!");
        // "Việt" typed with combining marks (NFD).
        assert_eq!(fold("Vie\u{0302}\u{0323}t"), "viet");
        assert_eq!(fold("ƯỜNG QUỐC"), "uong quoc");
    }

    #[test]
    fn finds_mentions_but_not_emails() {
        assert_eq!(mentions("chào @Vi_123 và @lan, @lan ơi"), ["vi_123", "lan"]);
        assert!(mentions("write to an@example.com please").is_empty());
        assert!(mentions("@ab is too short, @1abc starts with a digit").is_empty());
        assert_eq!(mentions("(@minh)"), ["minh"]);
    }

    #[test]
    fn username_rules() {
        for ok in ["vi_123", "abc", "a23456789012345678901234"] {
            assert!(valid_username(ok), "{ok}");
        }
        for bad in ["", "ab", "Vi123", "vĩ_123", "1abc", "_abc", "a b c", "a234567890123456789012345"] {
            assert!(!valid_username(bad), "{bad}");
        }
    }

    #[test]
    fn suggests_a_usable_username() {
        assert_eq!(suggest_username("Nguyễn Thị Lan"), "nguyenthilan");
        assert_eq!(suggest_username("7 Ann Lee 9x"), "annlee9x");
        assert!(valid_username(&suggest_username("Đặng Trần Côn")));
        assert_eq!(suggest_username("山田"), "");
    }

    #[test]
    fn trims_long_text_on_character_boundaries() {
        assert_eq!(ellipsize("xin   chào\nbạn", 50), "xin chào bạn");
        assert_eq!(ellipsize("đường dài quá", 6), "đường…");
    }

    #[test]
    fn initials_use_first_and_last_word() {
        assert_eq!(initials("Trần Quang Vĩ"), "TV");
        assert_eq!(initials("lan"), "L");
        assert_eq!(initials("🎉"), "");
    }

    #[test]
    fn given_names_follow_the_custom_of_the_name() {
        assert_eq!(given_name("Nguyễn Thị Lan"), "Lan");
        assert_eq!(given_name("Ann Lee"), "Ann");
        assert_eq!(given_name("Lê"), "Lê");
        assert_eq!(given_name(""), "");
    }
}
