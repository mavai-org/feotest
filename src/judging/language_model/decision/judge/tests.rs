//! Public native adapter replay of the portable choice vectors.
use super::*;
use crate::judging::language_model::test_server::{Reply, Server};
use sha2::{Digest, Sha256};

fn corpus(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("feotest-build/oracle/corpus/decision-judge")
        .join(format!("{name}.json"));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}
fn config() -> ChoiceConfig {
    ChoiceConfig {
        provider: "fixture",
        model: "museum-v1",
        question: "agreement",
        instructions: "Assess agreement with the reference.",
        labels: &[
            ("pass", "Conveys the reference answer."),
            ("fail", "Omits or contradicts the reference answer."),
            ("cannot-judge", "Insufficient evidence to assess agreement."),
        ],
        deadline_ms: 30000,
        attempts: 2,
        delay_ms: 0,
    }
}
fn profile(endpoint: &str) -> Value {
    json!({"deployment":"local-museum","model-revisions":{"museum-v1":corpus("identity")["effective"]["revision"]},"url":endpoint})
}

fn request(exchange: &Value) -> JudgeRequest {
    let request = JudgeRequest::new(
        exchange["input"].as_str().unwrap(),
        exchange["response"].as_str().unwrap(),
    );
    if let Some(rubric) = exchange["rubric"].as_str() {
        request.with_rubric(rubric)
    } else {
        request
    }
}

#[test]
fn every_request_matches_the_oracle_and_preserves_state_bytes() {
    let rows = corpus("requests");
    let raw = corpus("answers")[0]["wire"].as_str().unwrap().to_owned();
    let server = Server::start(vec![Reply::raw(200, &raw); rows.as_array().unwrap().len()]);
    let judge = ChoiceJudge::bind("review", config(), 0, &profile(&server.url)).unwrap();
    let mut ledger = TokenLedger::new();
    for row in rows.as_array().unwrap() {
        let request = request(&row["exchange"]);
        assert_eq!(ChoiceJudge::state(&request), row["state"]);
        let result = judge.judge(&request, &mut ledger).unwrap();
        assert_eq!(result.judgement().verdict(), "pass");
        let packet = server.bodies().pop().unwrap();
        assert_eq!(packet, row["request"]);
        assert_eq!(
            format!(
                "{:x}",
                Sha256::digest(packet["state"].as_str().unwrap().as_bytes())
            ),
            row["stateSha256"]
        );
    }
    assert_eq!(ledger.total(), 92);
}

#[test]
fn all_answer_vectors_retain_the_supplied_probability_and_cause() {
    for row in corpus("answers").as_array().unwrap() {
        let expected = &row["evidence"];
        let actual = if let Some(wire) = row["wire"].as_str() {
            let Ok((answer, _, _, _)) = decode(wire, &config()) else {
                assert_eq!(expected["cause"], "unusable-response", "{}", row["id"]);
                continue;
            };
            judgement(&answer, "agreement").unwrap()
        } else {
            judgement(
                &json!({"answers":{"agreement":row["canonical"]}}).to_string(),
                "agreement",
            )
            .unwrap()
        };
        if let Some(precise) = row["evidenceJson"].as_str() {
            let evidence = object(precise).unwrap();
            assert_eq!(
                actual.probability(),
                Some(field(&evidence, "probability").unwrap())
            );
            assert_eq!(actual.label(), Some("pass"));
        } else {
            assert_eq!(actual.cause(), expected["cause"]);
            assert_eq!(actual.label(), expected["label"].as_str());
            assert_eq!(
                actual.probability().map(|s| s.parse::<f64>().unwrap()),
                expected["probability"].as_f64()
            );
        }
    }
}

#[test]
fn fingerprint_dimensions_match_the_family_oracle() {
    let vectors = corpus("identity");
    for row in vectors["vectors"].as_array().unwrap() {
        let mut cfg = config();
        let mut entry = profile("http://127.0.0.1:1");
        let value = &row["value"];
        let mut pacing = 0;
        let change = row["change"].as_str().unwrap();
        match change {
            "revision" if value.is_null() => entry["model-revisions"] = json!({}),
            "deployment" if value.is_null() => {
                entry.as_object_mut().unwrap().remove("deployment");
            }
            "revision" => entry["model-revisions"]["museum-v1"] = value.clone(),
            "deployment" => entry["deployment"] = value.clone(),
            "deadline-ms" => cfg.deadline_ms = value.as_u64().unwrap(),
            "instructions" => cfg.instructions = "Compare every detail.",
            "meaning" => {
                cfg.labels = &[
                    ("pass", "Conveys the reference answer."),
                    ("fail", "Missing a fact."),
                    ("cannot-judge", "Insufficient evidence to assess agreement."),
                ];
            }
            "pacing" => pacing = 500,
            "retry" => cfg.attempts = 5,
            "unchanged" | "request-layout" | "reference" | "report-version" => (),
            _ => panic!("unknown oracle change {change}"),
        }
        let judge = ChoiceJudge::bind("review", cfg, pacing, &entry).unwrap();
        if change == "request-layout" {
            let mut future = judge.identity.clone();
            future["request-layout"] = value.clone();
            assert_eq!(fingerprint_of(&future), row["fingerprint"]);
        } else {
            assert_eq!(
                judge.fingerprint(),
                row["fingerprint"].as_str().unwrap_or("unresolved"),
                "{change}"
            );
        }
    }
}

#[test]
fn verified_binding_and_changed_wire_identity() {
    let vectors = corpus("identity");
    let base = ChoiceJudge::bind("review", config(), 0, &profile("http://127.0.0.1:1")).unwrap();
    assert_eq!(base.identity, vectors["effective"]);
    assert_eq!(base.fingerprint(), vectors["vectors"][0]["fingerprint"]);
    let mut changed = profile("http://127.0.0.1:1");
    changed["model-revisions"] = json!({});
    let unresolved = ChoiceJudge::bind("review", config(), 0, &changed).unwrap();
    assert_eq!(unresolved.fingerprint(), "unresolved");
    for row in corpus("bindings")
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["dispatch"] == true)
    {
        let mut wire: Value =
            serde_json::from_str(corpus("answers")[0]["wire"].as_str().unwrap()).unwrap();
        wire["model"] = row["returned"].clone();
        if !row["returnedRevision"].is_null() {
            wire["revision"] = row["returnedRevision"].clone();
        }
        let server = Server::start(vec![Reply::json(200, &wire)]);
        let mut entry = profile(&server.url);
        entry["model-revisions"]["museum-v1"] = row["verifiedRevision"].clone();
        let judge = ChoiceJudge::bind("review", config(), 0, &entry).unwrap();
        let result = judge.judge(&JudgeRequest::new("Q", "A"), &mut TokenLedger::new());
        assert_eq!(
            matches!(result, Err(JudgeFailure::Defect(_))),
            row["result"] == "identity-defect",
            "{}",
            row["id"]
        );
    }
}

#[test]
fn delivery_replays_the_authorised_attempts_and_classifies_first_and_later_refusals() {
    let wire = corpus("answers")[0]["wire"].as_str().unwrap().to_owned();
    for row in corpus("delivery").as_array().unwrap() {
        if row["id"] == "subject-failure" {
            continue;
        } // The contract layer exercises this case.
        let prior = row["prior"].as_u64().unwrap();
        let mut replies = vec![Reply::raw(200, &wire); usize::try_from(prior).unwrap()];
        for event in row["events"].as_array().unwrap() {
            replies.push(if event == "client-deadline" {
                Reply::raw(200, &wire).after(Duration::from_millis(160))
            } else if event == "invalid" {
                Reply::raw(200, "{}")
            } else {
                Reply::raw(u16::try_from(event.as_u64().unwrap()).unwrap(), &wire)
            });
        }
        let server = Server::start(replies);
        let mut cfg = config();
        cfg.attempts = u32::try_from(row["attempts"].as_u64().unwrap()).unwrap();
        cfg.deadline_ms = 100;
        let judge = ChoiceJudge::bind("review", cfg, 0, &profile(&server.url)).unwrap();
        let ask = || judge.judge(&JudgeRequest::new("q", "a"), &mut TokenLedger::new());
        for _ in 0..prior {
            ask().unwrap();
        }
        let result = match ask() {
            Ok(j) => j.judgement().verdict().into(),
            Err(JudgeFailure::Defect(_)) => "stop:judge-defect".to_owned(),
            Err(JudgeFailure::Undelivered(e)) => format!("undecided:{}", e.cause_label()),
        };
        assert_eq!(result, row["expected"], "{}", row["id"]);
        assert_eq!(
            u64::try_from(server.bodies().len()).unwrap(),
            prior + row["calls"].as_u64().unwrap()
        );
    }
}

#[test]
fn admission_rejects_ambiguous_or_incomplete_verdict_labels() {
    let entry = profile("http://127.0.0.1:1");
    for labels in [
        &[("pass", "p"), ("fail", "f")][..],
        &[("pass", "p"), ("fail", "f"), ("extra", "e")],
        &[
            ("pass", "p"),
            ("fail", "f"),
            ("cannot-judge", "c"),
            ("pass", "p"),
        ],
    ] {
        assert!(
            ChoiceJudge::bind("review", ChoiceConfig { labels, ..config() }, 0, &entry).is_err()
        );
    }
}
