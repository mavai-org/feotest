//! Identity of a measured service and its input corpus.

use crate::service_contract::ServiceContract;
use serde_json::Value;
use sha2::{Digest, Sha256};

// The shared baseline format uses the default JSON comma and colon spacing.
pub fn encode(v: &Value) -> String {
    match v {
        Value::Array(xs) => format!("[{}]", xs.iter().map(encode).collect::<Vec<_>>().join(", ")),
        Value::Object(fields) => format!(
            "{{{}}}",
            fields
                .iter()
                .map(|(k, v)| format!(
                    "{}: {}",
                    serde_json::to_string(k).expect("string"),
                    encode(v)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Number(n) if n.is_f64() => {
            let value = n.as_f64().expect("float");
            let scientific = format!("{value:e}");
            let (mantissa, power) = scientific.split_once('e').expect("scientific notation");
            let power: i32 = power.parse().expect("decimal exponent");
            if (-4..16).contains(&power) {
                n.to_string()
            } else {
                format!("{mantissa}e{power:+03}")
            }
        }
        _ => v.to_string(),
    }
}

/// Hash a sorted multiset of input identities, retaining duplicate entries.
pub fn corpus<C: ServiceContract>(contract: &C, inputs: &[C::Input]) -> Option<String> {
    let keys: Vec<Value> = inputs
        .iter()
        .map(|input| {
            contract
                .typed_input_identity(input)
                .or_else(|| contract.baseline_input_key(input).map(Value::String))
        })
        .collect::<Option<_>>()?;
    Some(fingerprint(&keys))
}

pub fn fingerprint(keys: &[Value]) -> String {
    let document = if keys.iter().all(Value::is_string) {
        let mut strings = keys.iter().filter_map(Value::as_str).collect::<Vec<_>>();
        strings.sort_unstable();
        encode(&serde_json::json!(strings))
    } else {
        let mut entries = keys.iter().map(encode).collect::<Vec<_>>();
        entries.sort_unstable();
        encode(&serde_json::json!({"typed-inputs":entries}))
    };
    format!("{:x}", Sha256::digest(document.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn family_corpus_identities() {
        let fixture: Value = serde_yaml::from_str(include_str!(
            "../../tests/conformance/interchange/inputs-identity.yaml"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let inputs = case["inputs"].as_array().unwrap();
            assert_eq!(
                fingerprint(inputs),
                case["inputsIdentity"].as_str().unwrap(),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn structured_keys_use_the_reference_spacing_and_preserve_string_contents() {
        assert_eq!(
            encode(&serde_json::json!([1e-5, 1e16, 1.0])),
            "[1e-05, 1e+16, 1.0]"
        );
        let values = serde_json::json!({"parts":["two, words: here",{"file":{"kind":"image","sha256":"abc"}}]});
        assert_eq!(
            encode(&values),
            r#"{"parts": ["two, words: here", {"file": {"kind": "image", "sha256": "abc"}}]}"#
        );
    }
}
