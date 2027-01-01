//! A JSON value, written and read by hand.
//!
//! Small on purpose: the crate's whole dependency list is `serde` and `ron`,
//! so a game picks the tool up without downloading anything it does not
//! already build. Reports are the only JSON here, and their shape is ours, so
//! a few hundred lines buy more than a dependency would.

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// A JSON value. Objects keep their keys sorted, so two reports of the same
/// run come out byte for byte the same and `diff` is readable.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    /// `null`, which is how an unmeasurable number is written.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// Any number. Not-a-number and infinity are written as `null`: JSON has
    /// no spelling for them, and a zero would be a lie.
    Number(f64),
    /// A string.
    String(String),
    /// An array.
    Array(Vec<Json>),
    /// An object.
    Object(BTreeMap<String, Json>),
}

impl Json {
    /// An object from pairs.
    pub fn object<K: Into<String>>(pairs: impl IntoIterator<Item = (K, Json)>) -> Self {
        Self::Object(pairs.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }

    /// A number, or `Null` when there is nothing to report.
    pub fn maybe(value: Option<f64>) -> Self {
        match value {
            Some(v) if v.is_finite() => Self::Number(v),
            _ => Self::Null,
        }
    }

    /// A string, or `Null`.
    pub fn maybe_text(value: Option<&str>) -> Self {
        value.map_or(Self::Null, |v| Self::String(v.to_owned()))
    }

    /// Pretty JSON with two-space indentation and a trailing newline.
    pub fn to_pretty(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, 0);
        out.push('\n');
        out
    }

    fn write(&self, out: &mut String, depth: usize) {
        let pad = |out: &mut String, depth: usize| {
            out.push('\n');
            for _ in 0..depth {
                out.push_str("  ");
            }
        };
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
            Self::Number(v) => write_number(out, *v),
            Self::String(v) => write_string(out, v),
            Self::Array(items) if items.is_empty() => out.push_str("[]"),
            Self::Array(items) => {
                out.push('[');
                for (k, item) in items.iter().enumerate() {
                    if k > 0 {
                        out.push(',');
                    }
                    pad(out, depth + 1);
                    item.write(out, depth + 1);
                }
                pad(out, depth);
                out.push(']');
            }
            Self::Object(pairs) if pairs.is_empty() => out.push_str("{}"),
            Self::Object(pairs) => {
                out.push('{');
                for (k, (key, value)) in pairs.iter().enumerate() {
                    if k > 0 {
                        out.push(',');
                    }
                    pad(out, depth + 1);
                    write_string(out, key);
                    out.push_str(": ");
                    value.write(out, depth + 1);
                }
                pad(out, depth);
                out.push('}');
            }
        }
    }

    /// The value under `key` of an object.
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Self::Object(pairs) => pairs.get(key),
            _ => None,
        }
    }

    /// The number here, if it is one. `Null` gives `None`, which is how an
    /// unmeasured reading survives a round trip.
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(v) => Some(*v),
            _ => None,
        }
    }

    /// The string here, if it is one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(v) => Some(v),
            _ => None,
        }
    }

    /// The boolean here, if it is one.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(v) => Some(*v),
            _ => None,
        }
    }

    /// The items here, if this is an array.
    pub fn as_array(&self) -> Option<&[Json]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    /// Reads a document. The error names the byte it stopped at.
    pub fn parse(text: &str) -> Result<Json, JsonError> {
        let bytes = text.as_bytes();
        let mut at = 0;
        let value = parse_value(bytes, &mut at)?;
        skip_space(bytes, &mut at);
        if at < bytes.len() {
            return Err(JsonError { at, what: "trailing text after the document".into() });
        }
        Ok(value)
    }
}

/// Where reading a document stopped and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonError {
    /// Byte offset in the text.
    pub at: usize,
    /// What was wrong there.
    pub what: String,
}

impl std::fmt::Display for JsonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "byte {}: {}", self.at, self.what)
    }
}

impl std::error::Error for JsonError {}

/// Whole numbers come out without a decimal point, the rest with at most six
/// places: a report is read by people as well as by programs.
fn write_number(out: &mut String, value: f64) {
    if !value.is_finite() {
        out.push_str("null");
    } else if value == value.trunc() && value.abs() < 1e15 {
        let _ = write!(out, "{}", value as i64);
    } else {
        let text = format!("{value:.6}");
        out.push_str(text.trim_end_matches('0').trim_end_matches('.'));
    }
}

fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn skip_space(bytes: &[u8], at: &mut usize) {
    while *at < bytes.len() && bytes[*at].is_ascii_whitespace() {
        *at += 1;
    }
}

fn expect(bytes: &[u8], at: &mut usize, word: &str) -> Result<(), JsonError> {
    if bytes[*at..].starts_with(word.as_bytes()) {
        *at += word.len();
        Ok(())
    } else {
        Err(JsonError { at: *at, what: format!("expected `{word}`") })
    }
}

fn parse_value(bytes: &[u8], at: &mut usize) -> Result<Json, JsonError> {
    skip_space(bytes, at);
    let Some(&first) = bytes.get(*at) else {
        return Err(JsonError { at: *at, what: "the document ends here".into() });
    };
    match first {
        b'n' => expect(bytes, at, "null").map(|()| Json::Null),
        b't' => expect(bytes, at, "true").map(|()| Json::Bool(true)),
        b'f' => expect(bytes, at, "false").map(|()| Json::Bool(false)),
        b'"' => parse_string(bytes, at).map(Json::String),
        b'[' => {
            *at += 1;
            let mut items = Vec::new();
            skip_space(bytes, at);
            if bytes.get(*at) == Some(&b']') {
                *at += 1;
                return Ok(Json::Array(items));
            }
            loop {
                items.push(parse_value(bytes, at)?);
                skip_space(bytes, at);
                match bytes.get(*at) {
                    Some(b',') => *at += 1,
                    Some(b']') => {
                        *at += 1;
                        return Ok(Json::Array(items));
                    }
                    _ => return Err(JsonError { at: *at, what: "expected `,` or `]`".into() }),
                }
            }
        }
        b'{' => {
            *at += 1;
            let mut pairs = BTreeMap::new();
            skip_space(bytes, at);
            if bytes.get(*at) == Some(&b'}') {
                *at += 1;
                return Ok(Json::Object(pairs));
            }
            loop {
                skip_space(bytes, at);
                let key = parse_string(bytes, at)?;
                skip_space(bytes, at);
                if bytes.get(*at) != Some(&b':') {
                    return Err(JsonError { at: *at, what: "expected `:`".into() });
                }
                *at += 1;
                pairs.insert(key, parse_value(bytes, at)?);
                skip_space(bytes, at);
                match bytes.get(*at) {
                    Some(b',') => *at += 1,
                    Some(b'}') => {
                        *at += 1;
                        return Ok(Json::Object(pairs));
                    }
                    _ => return Err(JsonError { at: *at, what: "expected `,` or `}`".into() }),
                }
            }
        }
        b'-' | b'0'..=b'9' => parse_number(bytes, at),
        other => Err(JsonError { at: *at, what: format!("unexpected `{}`", char::from(other)) }),
    }
}

fn parse_string(bytes: &[u8], at: &mut usize) -> Result<String, JsonError> {
    if bytes.get(*at) != Some(&b'"') {
        return Err(JsonError { at: *at, what: "expected a string".into() });
    }
    *at += 1;
    let mut text = String::new();
    loop {
        let Some(&c) = bytes.get(*at) else {
            return Err(JsonError { at: *at, what: "the string is not closed".into() });
        };
        *at += 1;
        match c {
            b'"' => return Ok(text),
            b'\\' => {
                let Some(&escape) = bytes.get(*at) else {
                    return Err(JsonError { at: *at, what: "the escape is cut off".into() });
                };
                *at += 1;
                match escape {
                    b'"' => text.push('"'),
                    b'\\' => text.push('\\'),
                    b'/' => text.push('/'),
                    b'n' => text.push('\n'),
                    b'r' => text.push('\r'),
                    b't' => text.push('\t'),
                    b'b' => text.push('\u{8}'),
                    b'f' => text.push('\u{c}'),
                    b'u' => {
                        let hex = bytes
                            .get(*at..*at + 4)
                            .and_then(|h| std::str::from_utf8(h).ok())
                            .and_then(|h| u32::from_str_radix(h, 16).ok());
                        let Some(code) = hex else {
                            return Err(JsonError { at: *at, what: "bad \\u escape".into() });
                        };
                        *at += 4;
                        // Lone surrogates cannot be a `char`; a report never
                        // holds one, so the placeholder is enough.
                        text.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                    }
                    other => {
                        return Err(JsonError { at: *at, what: format!("unknown escape `\\{}`", char::from(other)) });
                    }
                }
            }
            c => {
                // Multi-byte UTF-8 arrives byte by byte; gather the rest.
                let extra = match c {
                    0x00..=0x7f => 0,
                    0xc0..=0xdf => 1,
                    0xe0..=0xef => 2,
                    _ => 3,
                };
                let start = *at - 1;
                *at += extra;
                let Some(piece) = bytes.get(start..*at).and_then(|b| std::str::from_utf8(b).ok()) else {
                    return Err(JsonError { at: start, what: "not valid UTF-8".into() });
                };
                text.push_str(piece);
            }
        }
    }
}

fn parse_number(bytes: &[u8], at: &mut usize) -> Result<Json, JsonError> {
    let start = *at;
    while let Some(&c) = bytes.get(*at) {
        if c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E') {
            *at += 1;
        } else {
            break;
        }
    }
    std::str::from_utf8(&bytes[start..*at])
        .ok()
        .and_then(|t| t.parse::<f64>().ok())
        .map(Json::Number)
        .ok_or_else(|| JsonError { at: start, what: "not a number".into() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_as_people_expect() {
        let mut out = String::new();
        write_number(&mut out, 12.0);
        write_number(&mut out, 0.5);
        write_number(&mut out, 1.0 / 3.0);
        assert_eq!(out, "120.50.333333");
        assert_eq!(Json::Number(f64::NAN).to_pretty().trim(), "null");
    }

    #[test]
    fn a_document_survives_a_round_trip() {
        let document = Json::object([
            ("name", Json::String("frame \"p99\"\n".into())),
            ("value", Json::Number(16.75)),
            ("limit", Json::Null),
            ("ok", Json::Bool(true)),
            ("series", Json::Array(vec![Json::Number(1.0), Json::Number(-2.5)])),
            ("empty", Json::Array(vec![])),
            ("nested", Json::object([("ключ", Json::String("значение".into()))])),
        ]);
        let text = document.to_pretty();
        assert_eq!(Json::parse(&text).expect("valid"), document);
    }

    #[test]
    fn broken_documents_name_the_byte() {
        assert!(Json::parse("{\"a\" 1}").is_err());
        assert!(Json::parse("[1, 2").is_err());
        assert!(Json::parse("{} {}").is_err());
        let error = Json::parse("nul").expect_err("not a value");
        assert!(error.to_string().starts_with("byte 0:"), "{error}");
    }

    #[test]
    fn keys_come_out_sorted_so_two_runs_diff_cleanly() {
        let document = Json::object([("z", Json::Null), ("a", Json::Null), ("m", Json::Null)]);
        let text = document.to_pretty();
        let order: Vec<&str> = text.lines().filter_map(|l| l.trim().split('"').nth(1)).collect();
        assert_eq!(order, ["a", "m", "z"]);
    }
}
