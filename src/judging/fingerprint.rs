//! A judge's fingerprint: one value, computed one way by every framework.
//!
//! The fingerprint is the first 12 hexadecimal characters of the SHA-256
//! digest of the judge's content-determining configuration, written as one
//! JSON object in its canonical form (RFC 8785) and encoded as UTF-8.

use std::fmt::Write as _;

use serde_json::Value;
use sha2::{Digest, Sha256};

const FINGERPRINT_LENGTH: usize = 12;

/// The fingerprint of a judge's content-determining configuration.
///
/// ```
/// use feotest::judging::fingerprint_of;
/// use serde_json::json;
///
/// let a = fingerprint_of(&json!({"model": "m", "temperature": 0.0}));
/// let b = fingerprint_of(&json!({"temperature": 0, "model": "m"}));
/// assert_eq!(a, b);
/// assert_eq!(a.len(), 12);
/// ```
///
/// # Panics
///
/// Panics if the configuration holds a number with no canonical text here:
/// one that is not finite, or a fraction outside `[1e-6, 1e21)`. No
/// configuration key takes such a value.
#[must_use]
pub fn fingerprint_of(configuration: &Value) -> String {
    let digest = Sha256::digest(canonical_text(configuration).as_bytes());
    let mut hex = String::with_capacity(2 * digest.len());
    for byte in digest {
        write!(hex, "{byte:02x}").expect("writing to a String cannot fail");
    }
    hex.truncate(FINGERPRINT_LENGTH);
    hex
}

/// A JSON value as RFC 8785 writes it: members sorted by key, no
/// whitespace, numbers in their shortest form (`0.0` is `0`), strings with
/// the minimal escapes and every other character as itself.
///
/// # Panics
///
/// Panics as [`fingerprint_of`] does.
#[must_use]
pub fn canonical_text(value: &Value) -> String {
    let mut text = String::new();
    write_canonical(value, &mut text);
    text
}

fn write_canonical(value: &Value, text: &mut String) {
    match value {
        Value::Null => text.push_str("null"),
        Value::Bool(flag) => text.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => text.push_str(&canonical_number(number)),
        Value::String(string) => text.push_str(&quoted(string)),
        Value::Array(items) => {
            text.push('[');
            for (position, item) in items.iter().enumerate() {
                if position > 0 {
                    text.push(',');
                }
                write_canonical(item, text);
            }
            text.push(']');
        }
        Value::Object(members) => {
            let mut keys: Vec<&String> = members.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            text.push('{');
            for (position, key) in keys.into_iter().enumerate() {
                if position > 0 {
                    text.push(',');
                }
                text.push_str(&quoted(key));
                text.push(':');
                write_canonical(&members[key], text);
            }
            text.push('}');
        }
    }
}

fn quoted(string: &str) -> String {
    serde_json::to_string(string).expect("a string always serialises")
}

fn canonical_number(number: &serde_json::Number) -> String {
    if let Some(integer) = number.as_i64() {
        return integer.to_string();
    }
    if let Some(integer) = number.as_u64() {
        return integer.to_string();
    }
    let value = number
        .as_f64()
        .expect("a JSON number is an integer or a float");
    canonical_float(value)
}

/// A float's shortest text, an integral value without its fraction.
fn canonical_float(value: f64) -> String {
    assert!(value.is_finite(), "no canonical text for {value}");
    let magnitude = value.abs();
    assert!(
        magnitude == 0.0 || (1e-6..1e21).contains(&magnitude),
        "no canonical text for {value}: no configuration key takes such a value"
    );
    // Rust's Display writes the shortest text that reads back as the same
    // value, with no exponent, and an integral value with no fraction.
    format!("{value}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn members_are_sorted_and_whitespace_is_dropped() {
        let text = canonical_text(&json!({"b": [1, true], "a": {"d": null, "c": "x"}}));
        assert_eq!(text, r#"{"a":{"c":"x","d":null},"b":[1,true]}"#);
    }

    #[test]
    fn a_float_is_written_in_its_shortest_form() {
        assert_eq!(canonical_float(0.0), "0");
        assert_eq!(canonical_float(8000.0), "8000");
        assert_eq!(canonical_float(0.7), "0.7");
        assert_eq!(canonical_float(0.95), "0.95");
        assert_eq!(canonical_float(-1.5), "-1.5");
    }

    #[test]
    #[should_panic(expected = "no canonical text")]
    fn a_tiny_fraction_has_no_canonical_text_here() {
        let _ = canonical_float(1e-9);
    }

    #[test]
    #[should_panic(expected = "no canonical text")]
    fn a_non_finite_value_has_no_canonical_text() {
        let _ = canonical_float(f64::NAN);
    }

    #[test]
    fn strings_keep_their_characters_and_escape_minimally() {
        assert_eq!(quoted("Grüße \"q\"\n\t"), "\"Grüße \\\"q\\\"\\n\\t\"");
    }

    #[test]
    fn the_fingerprint_is_twelve_lower_case_hex_characters() {
        let fingerprint = fingerprint_of(&json!({"model": "m"}));
        assert_eq!(fingerprint.len(), 12);
        assert!(
            fingerprint
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
    }
}
