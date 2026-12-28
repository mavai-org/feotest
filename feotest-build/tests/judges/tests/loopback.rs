use mavai_mock_lm::{Config, Server};
use serde_json::Value;
use std::process::Command;

#[test]
fn generated_judges_send_the_declared_subjects_and_rubrics() {
    let config = Config::from_path("../../../tests/conformance/mock/judged.yaml").unwrap();
    let server = Server::start(config).unwrap();
    let compare_server =
        Server::start(Config::from_path("../../../tests/conformance/mock/judged.yaml").unwrap())
            .unwrap();
    let compared = Command::new(env!("CARGO_BIN_EXE_declared-judges"))
        .arg("compare")
        .env_clear()
        .env(
            "MAVAI_LLM_ENDPOINT",
            format!("{}/v1/chat/completions", compare_server.url()),
        )
        .status()
        .unwrap();
    assert!(compared.success());
    let status = Command::new(env!("CARGO_BIN_EXE_declared-judges"))
        .env_clear()
        .env(
            "MAVAI_LLM_ENDPOINT",
            format!("{}/v1/chat/completions", server.url()),
        )
        .status()
        .unwrap();
    assert!(status.success());
    let records: Vec<Value> = ureq::get(&format!("{}/__mock/requests", server.url()))
        .call()
        .unwrap()
        .into_json()
        .unwrap();
    let messages: Vec<_> = records
        .iter()
        .filter(|r| r["body"]["model"] == "mock/judge-a")
        .map(|r| &r["body"]["messages"])
        .collect();
    let refusals: Vec<_> = messages
        .iter()
        .filter(|m| {
            m[0]["content"]
                .as_str()
                .unwrap()
                .contains("refused the request")
        })
        .collect();
    assert_eq!(refusals.len(), 2);
    let envelopes: Vec<Value> = messages
        .iter()
        .filter_map(|m| {
            let (_, tail) = m[1]["content"].as_str()?.split_once("\n\n{")?;
            serde_json::from_str(&format!("{{{tail}")).ok()
        })
        .collect();
    assert!(
        envelopes
            .iter()
            .any(|v| v["response"] == "At most 4 g in 24 hours.")
    );
    assert!(
        envelopes
            .iter()
            .any(|v| v["response"] == r#"["NHS","BNF"]"#)
    );
    let equivalent: Vec<_> = records
        .iter()
        .filter(|r| r["body"]["model"] == "mock/judge-b")
        .collect();
    assert_eq!(equivalent.len(), 2);
    for call in equivalent {
        assert!(
            call["body"]["messages"][1]["content"]
                .as_str()
                .unwrap()
                .contains("\"rubric\"")
        );
    }
    assert!(messages.iter().any(|m| {
        m[1]["content"]
            .as_str()
            .unwrap()
            .contains("<reference></reference>")
    }));
}

#[test]
fn failure_and_exhaustion_cases_use_only_their_own_local_server() {
    for (model, count) in [
        ("mock/judge-metered", 2),
        ("mock/judge-slow", 1),
        ("mock/judge-rate-limited-twice", 6),
        ("mock/judge-unusable", 4),
        ("mock/judge-always-rate-limited", 12),
        ("mock/judge-cannot", 4),
        ("mock/judge-unauthorised", 1),
    ] {
        let config = Config::from_path("../../../tests/conformance/mock/judged.yaml").unwrap();
        let server = Server::start(config).unwrap();
        let status = Command::new(env!("CARGO_BIN_EXE_declared-judges"))
            .env_clear()
            .env(
                "MAVAI_LLM_ENDPOINT",
                format!("{}/v1/chat/completions", server.url()),
            )
            .env("MAVAI_LLM_MODEL", model)
            .status()
            .unwrap();
        assert!(status.success(), "{model}");
        let records: Vec<Value> = ureq::get(&format!("{}/__mock/requests", server.url()))
            .query("model", model)
            .call()
            .unwrap()
            .into_json()
            .unwrap();
        assert_eq!(records.len(), count, "{model}");
    }
}

#[test]
fn bound_museum_compares_by_input_occurrence_and_routes_only_the_rubric() {
    let server = Server::start(Config::from_path("museum.yaml").unwrap()).unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_declared-judges"))
        .arg("museum")
        .env_clear()
        .env(
            "MAVAI_LLM_ENDPOINT",
            format!("{}/v1/chat/completions", server.url()),
        )
        .status()
        .unwrap();
    assert!(status.success());
    let requests: Vec<Value> = ureq::get(&format!("{}/__mock/requests", server.url()))
        .call()
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(requests.len(), 16);
    let questions = [
        "When does the gallery open?",
        "When is entry free?",
        "When does the gallery open?",
        "When does the gallery open?",
    ];
    let responses = [
        "Opening time is 6 pm.",
        "There is no admission charge on Tuesdays.",
        "Opening time is 6 pm.",
        "Opening time is 6 pm.",
    ];
    let references = [
        "Opening time is 10 am.",
        "There is no admission charge on Tuesdays.",
        "Opening time is 6 pm.",
        "Opening time is 10 am.",
    ];
    for (i, trial) in requests[4..].chunks_exact(3).enumerate() {
        assert_eq!(trial[0]["body"]["model"], "mock/visitor-desk");
        assert_eq!(trial[0]["body"]["messages"][1]["content"], questions[i]);
        for (ordinal, judge) in trial[1..].iter().enumerate() {
            assert_eq!(judge["body"]["model"], "mock/museum-judge");
            let text = judge["body"]["messages"][1]["content"].as_str().unwrap();
            let (_, data) = text.split_once("\n\n{").unwrap();
            let request: Value = serde_json::from_str(&format!("{{{data}")).unwrap();
            let mut expected = serde_json::json!({"input":questions[i],"response":responses[i]});
            if ordinal == 1 {
                expected["rubric"] = serde_json::json!(references[i]);
            }
            assert_eq!(request, expected);
        }
    }
}
