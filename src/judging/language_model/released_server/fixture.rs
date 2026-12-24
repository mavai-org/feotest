//! Each test owns a loopback server with fresh model counters.
use std::sync::Arc;
use std::time::Duration;

use mavai_mock_lm::Config;
use serde_json::Value;

use super::super::{LanguageModelJudge, LanguageModelJudgeBuilder};

pub(super) struct Server(mavai_mock_lm::Server);

impl Server {
    pub(super) fn start() -> Self {
        let config = Config::from_path(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/conformance/mock/judged.yaml"
        ))
        .unwrap();
        Self(mavai_mock_lm::Server::start(config).unwrap())
    }

    pub(super) fn endpoint(&self) -> String {
        format!("{}/v1/chat/completions", self.0.url())
    }

    pub(super) fn judge(&self, builder: LanguageModelJudgeBuilder) -> Arc<LanguageModelJudge> {
        builder
            .build_in(&|key| (key == "MAVAI_LLM_ENDPOINT").then(|| self.endpoint()))
            .unwrap()
    }

    pub(super) fn records(&self, model: &str) -> Vec<Value> {
        ureq::get(&format!("{}/__mock/requests", self.0.url()))
            .query("model", model)
            .timeout(Duration::from_secs(5))
            .call()
            .unwrap()
            .into_json()
            .unwrap()
    }
}
