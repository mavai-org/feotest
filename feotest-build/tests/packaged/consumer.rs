mod generated {
    include!(concat!(env!("OUT_DIR"), "/feotest_contract.rs"));
}
mod case;

use feotest::controls::{Cost, TokenLedger};
use feotest::criteria::{CriterionOutcome, Sample};
use feotest::service_contract::ServiceContract;
use mavai_mock_lm::{Config, Server};
use serde_json::Value;
use std::process::Command;

fn evaluate<C: ServiceContract<Output = String>>(contract: C, inputs: Vec<C::Input>) {
    let criteria = contract.criteria();
    let mut results = Vec::new();
    for input in inputs {
        let text = contract
            .invoke(&input, &mut Cost::new(contract.service_name()))
            .unwrap();
        let sample = Sample::new(&input, &text).judged_input(contract.judged_input(&input));
        let rows = criteria
            .evaluate_sample(&sample, &mut TokenLedger::new())
            .unwrap();
        results.push(rows.iter().map(|r| r.outcome()).collect::<Vec<_>>());
    }
    assert_eq!(results, case::EXPECTED);
}

fn messages(record: &Value) -> &[Value] {
    record["body"]["messages"].as_array().unwrap()
}
fn envelope(record: &Value) -> Value {
    let (_, tail) = messages(record)[1]["content"]
        .as_str()
        .unwrap()
        .split_once("\n\n{")
        .unwrap();
    serde_json::from_str(&format!("{{{tail}")).unwrap()
}
fn main() {
    if std::env::args().nth(1).as_deref() == Some("evaluate") {
        let endpoint = std::env::var("MAVAI_LLM_ENDPOINT").unwrap();
        assert!(endpoint.starts_with("http://127.0.0.1:"));
        case::run();
        return;
    }
    let server =
        Server::start(Config::from_path(std::env::args_os().nth(1).unwrap()).unwrap()).unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .arg("evaluate")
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
    case::verify(&records);
}
