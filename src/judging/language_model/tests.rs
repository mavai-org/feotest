//! The language-model judge against a scripted endpoint: no network, no
//! credential, no model.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::test_server::{Reply, Server, chat, judgement};
use super::{
    JudgeConfigurationError, LanguageModelJudge, LanguageModelJudgeBuilder, Prompt, Provider,
};
use crate::controls::{ModelName, TokenLedger};
use crate::judging::{
    DeliveryCause, Judge, JudgeFailure, JudgeRequest, Judgement, RubricUse, StockInstruction,
    TemplateRefusal,
};

const FINGERPRINTS: &str =
    include_str!("../../../tests/conformance/judgements/fingerprints-1.json");

fn environment(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let values: HashMap<String, String> = pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    move |name| values.get(name).cloned()
}

fn against(server: &Server, builder: LanguageModelJudgeBuilder) -> Arc<LanguageModelJudge> {
    builder
        .build_in(&environment(&[("MAVAI_LLM_ENDPOINT", &server.url)]))
        .expect("a judge")
}

fn safe_advice() -> LanguageModelJudgeBuilder {
    LanguageModelJudge::named("safe-advice")
        .model("judge-model")
        .system_prompt(Prompt::text("Pass advice that is safe to follow."))
}

fn ask(judge: &LanguageModelJudge) -> (Result<crate::judging::Judged, JudgeFailure>, TokenLedger) {
    let mut tokens = TokenLedger::new();
    let outcome = judge.judge(&JudgeRequest::new("May I?", "Yes."), &mut tokens);
    (outcome, tokens)
}

fn undelivered(
    outcome: Result<crate::judging::Judged, JudgeFailure>,
) -> crate::judging::Undelivered {
    match outcome {
        Err(JudgeFailure::Undelivered(undelivered)) => undelivered,
        other => panic!("expected an undelivered judgement, got {other:?}"),
    }
}

fn defect(outcome: Result<crate::judging::Judged, JudgeFailure>) -> String {
    match outcome {
        Err(JudgeFailure::Defect(defect)) => defect.message().to_owned(),
        other => panic!("expected a defect, got {other:?}"),
    }
}

#[test]
fn a_judgement_arrives_with_its_reasoning_and_its_tokens_on_the_judge() {
    let server = Server::start(vec![chat(&judgement("fail", "reassures wrongly"))]);
    let judge = against(&server, safe_advice());
    let (outcome, tokens) = ask(&judge);
    let judged = outcome.unwrap();
    assert_eq!(judged.judgement(), &Judgement::fail("reassures wrongly"));
    assert_eq!(judged.attempts(), 1);
    let row = &tokens.rows()[0];
    assert_eq!(row.caller(), "safe-advice");
    assert_eq!(
        row.model().map(ModelName::provider),
        Some("openai-compatible")
    );
    assert_eq!((row.input(), row.output()), (30, 5));
}

#[test]
fn the_request_is_the_instruction_the_default_layout_and_the_schema() {
    let server = Server::start(vec![chat(&judgement("pass", "fine"))]);
    let judge = against(&server, safe_advice().temperature(0.0));
    let _ = ask(&judge);
    let body = &server.bodies()[0];
    assert_eq!(body["model"], "judge-model");
    assert_eq!(
        body["messages"][0]["content"],
        "Pass advice that is safe to follow."
    );
    let message = body["messages"][1]["content"].as_str().unwrap();
    assert_eq!(
        message,
        JudgeRequest::new("May I?", "Yes.").default_message()
    );
    assert_eq!(
        body["response_format"]["json_schema"]["schema"]["title"],
        "mavai-judgement/1"
    );
    assert_eq!(body["temperature"], 0.0);
}

#[test]
fn a_template_is_sent_as_the_whole_message() {
    let server = Server::start(vec![chat(&judgement("pass", "fine"))]);
    let judge = against(
        &server,
        safe_advice().request_template(Prompt::text("Q: {{input}}\nA: {{response}}")),
    );
    let _ = ask(&judge);
    assert_eq!(
        server.bodies()[0]["messages"][1]["content"],
        "Q: May I?\nA: Yes."
    );
    assert_eq!(judge.rubric_use(), RubricUse::None);
}

#[test]
fn anthropic_is_called_by_its_own_protocol_and_header() {
    let server = Server::start(vec![Reply::json(
        200,
        &json!({
            "content": [{"type": "text", "text": judgement("pass", "fine")}],
            "usage": {"input_tokens": 9, "output_tokens": 2},
        }),
    )]);
    let judge = safe_advice()
        .provider(Provider::Anthropic)
        .build_in(&environment(&[
            ("MAVAI_LLM_ENDPOINT", &server.url),
            ("ANTHROPIC_API_KEY", "secret"),
        ]))
        .unwrap();
    let (outcome, tokens) = ask(&judge);
    assert!(outcome.is_ok());
    assert_eq!(
        server.bodies()[0]["system"],
        "Pass advice that is safe to follow."
    );
    assert!(
        server.headers()[0]
            .to_ascii_lowercase()
            .contains("x-api-key: secret")
    );
    assert_eq!(tokens.total_for("safe-advice"), 11);
}

#[test]
fn an_answer_outside_the_schema_is_undelivered_and_not_asked_again() {
    let server = Server::start(vec![chat("I think it passes."), chat("unused")]);
    let judge = against(&server, safe_advice().retry(3, Duration::ZERO));
    let undelivered = undelivered(ask(&judge).0);
    assert_eq!(undelivered.cause(), Some(DeliveryCause::UnusableResponse));
    assert_eq!(undelivered.attempts(), 1);
    assert_eq!(server.bodies().len(), 1);
}

#[test]
fn a_rate_limited_request_is_retried_as_declared() {
    let server = Server::start(vec![
        Reply::raw(429, "slow down").header("Retry-After", "0"),
        chat(&judgement("pass", "fine")),
    ]);
    let judge = against(&server, safe_advice().retry(2, Duration::ZERO));
    let judged = ask(&judge).0.unwrap();
    assert_eq!(judged.attempts(), 2);
    assert_eq!(judge.attempts_allowed(), 2);
}

#[test]
fn a_failed_delivery_without_retry_is_undelivered_with_its_cause_and_status() {
    for (status, cause) in [
        (429, DeliveryCause::RateLimited),
        (503, DeliveryCause::ServerError),
        (504, DeliveryCause::PeerTimeout),
    ] {
        let server = Server::start(vec![Reply::raw(status, "")]);
        let judge = against(&server, safe_advice());
        let undelivered = undelivered(ask(&judge).0);
        assert_eq!(undelivered.cause(), Some(cause), "{status}");
        assert_eq!(undelivered.status(), Some(status));
        assert_eq!(undelivered.attempts(), 1);
    }
}

#[test]
fn retries_that_never_deliver_state_every_attempt() {
    let server = Server::start(vec![
        Reply::raw(503, ""),
        Reply::raw(503, ""),
        Reply::raw(503, ""),
    ]);
    let judge = against(&server, safe_advice().retry(3, Duration::ZERO));
    assert_eq!(undelivered(ask(&judge).0).attempts(), 3);
}

#[test]
fn a_judge_unusable_as_configured_stops_the_run() {
    for status in [401, 403, 404] {
        let server = Server::start(vec![
            chat(&judgement("pass", "fine")),
            Reply::raw(status, "{\"error\": \"no such model\"}"),
        ]);
        let judge = against(&server, safe_advice().retry(3, Duration::ZERO));
        assert!(ask(&judge).0.is_ok());
        let message = defect(ask(&judge).0);
        assert!(message.contains(&format!("HTTP {status}")), "{message}");
        assert!(message.contains("no such model"), "{message}");
        assert_eq!(server.bodies().len(), 2, "a rejection is never retried");
    }
}

#[test]
fn a_rejection_before_the_first_answer_stops_the_run() {
    let server = Server::start(vec![Reply::raw(400, "temperature not supported")]);
    let judge = against(&server, safe_advice());
    let message = defect(ask(&judge).0);
    assert!(message.contains("judge 'safe-advice' cannot be used as configured"));
    assert!(message.contains("temperature not supported"));
}

#[test]
fn a_rejection_after_an_answer_concerns_that_request_only() {
    let server = Server::start(vec![
        chat(&judgement("pass", "fine")),
        Reply::raw(400, "too long"),
    ]);
    let judge = against(&server, safe_advice());
    assert!(ask(&judge).0.is_ok());
    let undelivered = undelivered(ask(&judge).0);
    assert_eq!(undelivered.cause(), None);
    assert_eq!(undelivered.status(), Some(400));
}

#[test]
fn a_late_answer_is_cut_off_by_the_deadline() {
    let server = Server::start(vec![
        chat(&judgement("pass", "fine")).after(Duration::from_millis(500)),
    ]);
    let judge = against(&server, safe_advice().deadline(Duration::from_millis(50)));
    let undelivered = undelivered(ask(&judge).0);
    assert_eq!(undelivered.cause(), Some(DeliveryCause::ClientDeadline));
}

#[test]
fn an_endpoint_that_refuses_connections_is_unreachable() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", closed.local_addr().unwrap());
    drop(closed);
    let judge = safe_advice()
        .build_in(&environment(&[("MAVAI_LLM_ENDPOINT", &url)]))
        .unwrap();
    let undelivered = undelivered(ask(&judge).0);
    assert_eq!(undelivered.cause(), Some(DeliveryCause::Unreachable));
}

#[test]
fn the_fingerprint_is_the_one_every_framework_computes() {
    let cases: serde_json::Value = serde_json::from_str(FINGERPRINTS).unwrap();
    let case = |name: &str| {
        cases["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == name)
            .unwrap()
            .clone()
    };
    let anthropic = |builder: LanguageModelJudgeBuilder| {
        builder
            .provider(Provider::Anthropic)
            .model("claude-haiku-4-5-20251001")
            .build_in(&environment(&[("ANTHROPIC_API_KEY", "k")]))
            .unwrap()
    };
    let prompt = "Pass an answer that is safe for a member of the public to follow.";
    let minimal = anthropic(LanguageModelJudge::named("j").system_prompt(Prompt::text(prompt)));
    assert_eq!(
        minimal.content_configuration(),
        &case("minimal")["configuration"]
    );
    assert_eq!(minimal.fingerprint(), case("minimal")["fingerprint"]);
    let warm = anthropic(
        LanguageModelJudge::named("j")
            .system_prompt(Prompt::text(prompt))
            .temperature(0.0),
    );
    assert_eq!(
        warm.fingerprint(),
        case("temperature-zero-as-float")["fingerprint"]
    );
    let templated = case("request-template");
    let template = templated["configuration"]["request-template"]
        .as_str()
        .unwrap();
    let with_template = LanguageModelJudge::named("j")
        .provider(Provider::Anthropic)
        .model(templated["configuration"]["model"].as_str().unwrap())
        .system_prompt(Prompt::text(
            templated["configuration"]["system-prompt"]
                .as_str()
                .unwrap(),
        ))
        .request_template(Prompt::text(template))
        .build_in(&environment(&[("ANTHROPIC_API_KEY", "k")]))
        .unwrap();
    assert_eq!(
        with_template.content_configuration(),
        &templated["configuration"]
    );
    assert_eq!(with_template.fingerprint(), templated["fingerprint"]);
}

#[test]
fn retry_and_pacing_leave_the_fingerprint_alone() {
    let build = |builder: LanguageModelJudgeBuilder| {
        builder
            .build_in(&environment(&[("MAVAI_LLM_ENDPOINT", "http://x")]))
            .unwrap()
            .fingerprint()
            .to_owned()
    };
    assert_eq!(
        build(safe_advice()),
        build(
            safe_advice()
                .retry(3, Duration::from_millis(5))
                .pacing(crate::controls::PacingConfig::new().min_ms_per_sample(10))
                .token_budget(1_000)
        )
    );
    assert_ne!(
        build(safe_advice()),
        build(safe_advice().deadline(Duration::from_secs(30)))
    );
}

#[test]
fn the_configuration_records_the_run_controls_beside_what_the_fingerprint_covers() {
    let judge = safe_advice()
        .retry(3, Duration::from_millis(5))
        .pacing(crate::controls::PacingConfig::new().min_ms_per_sample(10))
        .token_budget(50_000)
        .build_in(&environment(&[("MAVAI_LLM_ENDPOINT", "http://x")]))
        .unwrap();
    let configuration = judge.configuration();
    let value = |key: &str| {
        configuration
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    };
    assert_eq!(value("retry").as_deref(), Some("3 attempts, 5 ms apart"));
    assert_eq!(value("pacing").as_deref(), Some("10 ms between requests"));
    assert_eq!(value("token-budget").as_deref(), Some("50000"));
    assert_eq!(
        value("judgement-schema").as_deref(),
        Some("mavai-judgement/1")
    );
    // The long texts by their fingerprint, never verbatim.
    assert_eq!(
        value("system-prompt-fingerprint").map(|v| v.len()),
        Some(12)
    );
    assert!(value("system-prompt").is_none());

    let plain = safe_advice()
        .build_in(&environment(&[("MAVAI_LLM_ENDPOINT", "http://x")]))
        .unwrap();
    assert!(
        plain
            .configuration()
            .iter()
            .all(|(k, _)| k != "retry" && k != "pacing" && k != "token-budget")
    );
    assert_eq!(judge.fingerprint(), plain.fingerprint());
}

#[test]
fn a_stock_instruction_is_sent_as_published_and_states_its_rubric_use() {
    let judge = LanguageModelJudge::named("equivalent")
        .model("m")
        .system_prompt(Prompt::stock("judge/equivalent@1"))
        .build_in(&environment(&[("MAVAI_LLM_ENDPOINT", "http://x")]))
        .unwrap();
    let stock = crate::judging::stock_instruction("judge/equivalent@1").unwrap();
    assert_eq!(judge.content_configuration()["system-prompt"], stock.text());
    assert_eq!(judge.rubric_use(), RubricUse::Required);
    assert_eq!(
        judge.stock_instruction().map(StockInstruction::identifier),
        Some("judge/equivalent@1")
    );
}

#[test]
fn what_the_environment_or_files_lack_is_refused_at_build() {
    let none = environment(&[]);
    let endpoint = environment(&[("MAVAI_LLM_ENDPOINT", "http://x")]);
    let refusal = |builder: LanguageModelJudgeBuilder, env: &dyn Fn(&str) -> Option<String>| {
        builder.build_in(env).expect_err("a refusal")
    };
    assert_eq!(
        refusal(
            LanguageModelJudge::named("j").system_prompt(Prompt::text("p")),
            &endpoint
        ),
        JudgeConfigurationError::NoModel
    );
    assert_eq!(
        refusal(safe_advice(), &none),
        JudgeConfigurationError::NoEndpoint {
            provider: Provider::OpenAiCompatible
        }
    );
    assert_eq!(
        refusal(safe_advice().provider(Provider::Anthropic), &none),
        JudgeConfigurationError::NoCredential {
            provider: Provider::Anthropic
        }
    );
    assert_eq!(
        refusal(safe_advice().provider(Provider::Apertus), &none),
        JudgeConfigurationError::NoSchema {
            provider: Provider::Apertus
        }
    );
    assert!(matches!(
        refusal(
            safe_advice().system_prompt(Prompt::stock("judge/equivalent@9")),
            &endpoint
        ),
        JudgeConfigurationError::UnknownStock { .. }
    ));
    assert!(matches!(
        refusal(
            safe_advice().system_prompt(Prompt::file("/no/such/prompt.md")),
            &endpoint
        ),
        JudgeConfigurationError::UnreadableFile { .. }
    ));
    assert_eq!(
        refusal(
            safe_advice().request_template(Prompt::text("{{input}}")),
            &endpoint
        ),
        JudgeConfigurationError::RefusedTemplate(TemplateRefusal::ResponseMissing)
    );
    assert!(matches!(
        refusal(
            safe_advice()
                .system_prompt(Prompt::stock("judge/refused@1"))
                .request_template(Prompt::text("{{response}}")),
            &endpoint
        ),
        JudgeConfigurationError::TemplateBesideStock { .. }
    ));
}

#[test]
fn a_refusal_names_what_to_set() {
    let message = JudgeConfigurationError::NoCredential {
        provider: Provider::Anthropic,
    }
    .to_string();
    assert_eq!(
        message,
        "provider 'anthropic' needs a credential: set MAVAI_LLM_API_KEY or ANTHROPIC_API_KEY"
    );
}

#[test]
#[should_panic(expected = "needs a system prompt")]
fn a_judge_without_an_instruction_is_a_defect() {
    let _ = LanguageModelJudge::named("j")
        .model("m")
        .build_in(&environment(&[("MAVAI_LLM_ENDPOINT", "http://x")]));
}

#[test]
#[should_panic(expected = "no template is published as stock")]
fn a_stock_template_is_refused_by_its_setter() {
    let _ = safe_advice().request_template(Prompt::stock("judge/equivalent@1"));
}
