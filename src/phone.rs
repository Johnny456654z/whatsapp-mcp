//! Phone numbers as people type them, turned into the international digits
//! WhatsApp uses ("447700900123").

use std::sync::Mutex;

/// Calling code of the linked phone, used for numbers typed the local way.
static HOME_CODE: Mutex<Option<String>> = Mutex::new(None);

/// Remember the country of a full international number (the linked phone's).
pub fn set_home_from(digits: &str) {
    if is_valid(digits) {
        *HOME_CODE.lock().unwrap() = Some(calling_code(digits).to_string());
    }
}

pub fn home_code() -> Option<String> {
    HOME_CODE.lock().unwrap().clone()
}

/// International digits: 8 to 15 of them, never starting with 0 (ITU E.164).
pub fn is_valid(digits: &str) -> bool {
    (8..=15).contains(&digits.len())
        && digits.bytes().all(|b| b.is_ascii_digit())
        && !digits.starts_with('0')
}

/// Turns typed input into international digits. `home` is the calling code to
/// assume for a local number such as "07700 900123".
pub fn normalize(input: &str, home: Option<&str>) -> Result<String, &'static str> {
    let s = input.trim();
    if s.is_empty() {
        return Err("Type a phone number");
    }
    let ok = |(i, c): (usize, char)| c.is_ascii_digit() || " -().\u{a0}".contains(c) || (c == '+' && i == 0);
    if !s.char_indices().all(ok) {
        return Err("Use digits only, like +44 7700 900123");
    }
    let digits: String = s.chars().filter(char::is_ascii_digit).collect();
    let full = if s.starts_with('+') {
        digits
    } else if let Some(rest) = digits.strip_prefix("00") {
        rest.to_string()
    } else if let Some(rest) = digits.strip_prefix('0') {
        match home {
            Some(code) => format!("{code}{rest}"),
            None => return Err("Add the country code, like +44"),
        }
    } else if home == Some("1") && digits.len() == 10 {
        format!("1{digits}")
    } else {
        digits
    };
    match full.len() {
        _ if full.starts_with('0') => Err("Check the country code"),
        0..8 => Err("That number is too short"),
        8..=15 => Ok(full),
        _ => Err("That number is too long"),
    }
}

/// The calling code at the start of an international number. Codes have one
/// digit (1, 7), two (the ones listed) or three (all others).
fn calling_code(digits: &str) -> &str {
    const TWO: [&str; 42] = [
        "20", "27", "30", "31", "32", "33", "34", "36", "39", "40", "41", "43", "44", "45", "46", "47", "48", "49",
        "51", "52", "53", "54", "55", "56", "57", "58", "60", "61", "62", "63", "64", "65", "66", "81", "82", "84",
        "86", "90", "91", "92", "93", "94",
    ];
    let n = match digits.as_bytes() {
        [b'1' | b'7', ..] => 1,
        _ if digits.len() < 3 => digits.len(),
        _ if TWO.contains(&&digits[..2]) || matches!(&digits[..2], "95" | "98") => 2,
        _ => 3,
    };
    &digits[..n]
}

/// "447700900123" -> "+44 770 090 0123".
pub fn pretty(digits: &str) -> String {
    if !is_valid(digits) {
        return format!("+{digits}");
    }
    let code = calling_code(digits);
    let rest = &digits[code.len()..];
    let (head, last) = rest.split_at(rest.len().saturating_sub(4));
    let (first, mid) = head.split_at(head.len().saturating_sub(3));
    let mut out = format!("+{code}");
    for part in [first, mid, last] {
        if !part.is_empty() {
            out.push(' ');
            out.push_str(part);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_forms_match() {
        for s in ["+44 7700 900123", "0044-7700-900123", "447700900123", "07700 900123", "(07700) 900.123"] {
            assert_eq!(normalize(s, Some("44")).as_deref(), Ok("447700900123"), "{s}");
        }
        assert_eq!(normalize("555 010 0123", Some("1")).as_deref(), Ok("15550100123"));
    }

    #[test]
    fn bad_input_is_refused() {
        for s in ["", "abc", "123@g.us", "447700900123@s.whatsapp.net", "+44", "44+7700900123", "+0044770090012", "1234567890123456"] {
            assert!(normalize(s, Some("44")).is_err(), "{s}");
        }
        assert!(normalize("07700900123", None).is_err());
    }

    #[test]
    fn shown_with_country_code() {
        assert_eq!(pretty("447700900123"), "+44 770 090 0123");
        assert_eq!(pretty("15550100123"), "+1 555 010 0123");
        assert_eq!(calling_code("972500000000"), "972");
    }
}
