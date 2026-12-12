//! JavaScript string semantics needed for byte-identical ports: UTF-16 lengths, `trim`, whitespace
//! classes, base-36 rendering and the `replace(/[^a-zA-Z0-9_-]/g, '_')` idiom.

/// JS `String#length` (UTF-16 code units).
pub fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Characters matched by JS `\s` (and trimmed by `String#trim`). Differs from Rust's
/// `char::is_whitespace`: includes U+FEFF and excludes U+0085.
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\u{0009}' | '\u{000A}' | '\u{000B}' | '\u{000C}' | '\u{000D}' | '\u{0020}' | '\u{00A0}'
            | '\u{1680}' | '\u{2000}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}'
            | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

/// JS `String#trim`.
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// JS `String(n).toString(36)` for a non-negative integer.
pub fn to_base36(mut n: u64) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return "0".to_string();
    }
    let mut buf = Vec::new();
    while n > 0 {
        buf.push(DIGITS[(n % 36) as usize]);
        n /= 36;
    }
    buf.reverse();
    String::from_utf8(buf).expect("ascii digits")
}

/// JS `s.replace(/[^a-zA-Z0-9_-]/g, '_')`. JS regexes without the `u` flag work on UTF-16 code
/// units, so every unit of a non-BMP character becomes its own underscore.
pub fn replace_non_id_chars(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
        } else {
            for _ in 0..c.len_utf16() {
                out.push('_');
            }
        }
    }
    out
}

/// JS `s.toLowerCase()`.
pub fn js_lower(s: &str) -> String {
    s.to_lowercase()
}

/// Splits on runs of characters that are NOT in `keep`, the way
/// `s.split(/[^<keep>]+/)` does, then drops empty pieces (every caller filters by length >= 1).
pub fn split_on_non<'a>(s: &'a str, keep: impl Fn(char) -> bool) -> Vec<&'a str> {
    s.split(|c: char| !keep(c)).filter(|t| !t.is_empty()).collect()
}

/// `JSON.stringify(s)` for a string value.
pub fn json_string(s: &str) -> String {
    serde_json::to_string(s).expect("string serialization cannot fail")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_and_trim() {
        assert_eq!(js_len("a\u{1F600}"), 3);
        assert_eq!(js_trim("\u{FEFF} hi \u{00A0}"), "hi");
        assert_eq!(js_trim("\u{0085}x"), "\u{0085}x");
    }

    #[test]
    fn base36_and_replace() {
        assert_eq!(to_base36(0), "0");
        assert_eq!(to_base36(35), "z");
        assert_eq!(to_base36(36), "10");
        assert_eq!(replace_non_id_chars("a b\u{1F600}"), "a_b__");
    }
}
