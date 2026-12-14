//! A judge's request and fingerprint, held against the cases every mavai
//! framework is held against (`tests/conformance/judgements/`, vendored
//! byte for byte from mavai-R v0.17.1).

use feotest::judging::{
    JudgeRequest, RequestTemplate, TemplateRefusal, canonical_text, fingerprint_of,
};
use serde_json::Value;

fn cases(file: &str) -> Value {
    let path = format!(
        "{}/tests/conformance/judgements/{file}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(path).expect("a vendored case file"))
        .expect("a JSON case file")
}

fn request(case: &Value) -> JudgeRequest {
    let request = JudgeRequest::new(
        case["input"].as_str().unwrap(),
        case["response"].as_str().unwrap(),
    );
    match case.get("rubric").and_then(Value::as_str) {
        Some(rubric) => request.with_rubric(rubric),
        None => request,
    }
}

/// The fixed text exactly; the object's keys in order and its string
/// values; whitespace and the escaping of non-ASCII characters free.
#[test]
fn the_default_layout_matches_every_golden_request() {
    let golden = cases("golden-requests-1.json");
    for case in golden["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let sent = request(case).default_message();
        let expected = case["userMessage"].as_str().unwrap();
        let (sent_text, sent_object) = sent.split_once("\n\n{").expect(name);
        let (expected_text, expected_object) = expected.split_once("\n\n{").expect(name);
        assert_eq!(sent_text, expected_text, "{name}: the fixed text");
        let sent_object: serde_json::Map<String, Value> =
            serde_json::from_str(&format!("{{{sent_object}")).expect(name);
        let expected_object: serde_json::Map<String, Value> =
            serde_json::from_str(&format!("{{{expected_object}")).expect(name);
        assert_eq!(sent_object, expected_object, "{name}: the values");
        let keys = |object: &str| -> Vec<usize> {
            ["\"input\"", "\"response\"", "\"rubric\""]
                .iter()
                .filter_map(|key| object.find(key))
                .collect()
        };
        let order = keys(&sent);
        assert!(
            order.windows(2).all(|pair| pair[0] < pair[1]),
            "{name}: key order"
        );
        assert_eq!(
            order.len(),
            keys(expected).len(),
            "{name}: the keys present"
        );
    }
}

#[test]
fn a_template_renders_every_case_byte_for_byte() {
    let templated = cases("templated-requests-1.json");
    for case in templated["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let template = RequestTemplate::new(case["template"].as_str().unwrap()).expect(name);
        assert_eq!(
            request(case).templated_message(&template),
            case["userMessage"].as_str().unwrap(),
            "{name}"
        );
    }
}

#[test]
fn every_refused_template_is_refused_for_its_reason() {
    let templated = cases("templated-requests-1.json");
    for case in templated["refused"].as_array().unwrap() {
        let template = case["template"].as_str().unwrap();
        let refusal = RequestTemplate::new(template).expect_err(template);
        let reason = match refusal {
            TemplateRefusal::UnknownPlaceholder { .. } => "unknown-placeholder",
            TemplateRefusal::ResponseMissing => "response-missing",
        };
        assert_eq!(reason, case["refusal"].as_str().unwrap(), "{template:?}");
    }
}

#[test]
fn every_fingerprint_case_is_computed_to_its_text_and_value() {
    let fingerprints = cases("fingerprints-1.json");
    for case in fingerprints["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let configuration = &case["configuration"];
        assert_eq!(
            canonical_text(configuration),
            case["canonical"].as_str().unwrap(),
            "{name}: canonical text"
        );
        assert_eq!(
            fingerprint_of(configuration),
            case["fingerprint"].as_str().unwrap(),
            "{name}: fingerprint"
        );
    }
}
