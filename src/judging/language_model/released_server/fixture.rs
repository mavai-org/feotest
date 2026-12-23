//! Each test owns a loopback server with fresh model counters.
use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use serde_json::Value;

use super::super::{LanguageModelJudge, LanguageModelJudgeBuilder};

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) struct Server {
    _process: Process,
    base: String,
}

impl Server {
    pub(super) fn start() -> Self {
        let bin = std::env::var_os("MAVAI_MOCK_LM_BIN")
            .expect("set MAVAI_MOCK_LM_BIN to the released executable");
        let mut process = Process(
            Command::new(bin)
                .args([
                    "--config",
                    concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/tests/conformance/mock/judged.yaml"
                    ),
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("start mock server"),
        );
        let stdout = process.0.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(BufReader::new(stdout).lines().next());
        });
        let base = rx
            .recv_timeout(Duration::from_secs(15))
            .expect("server startup timed out")
            .expect("server exited before printing its address")
            .expect("read server address");
        let address: SocketAddrV4 = base.strip_prefix("http://").unwrap().parse().unwrap();
        assert_eq!(*address.ip(), Ipv4Addr::LOCALHOST);
        Self {
            _process: process,
            base,
        }
    }

    pub(super) fn endpoint(&self) -> String {
        format!("{}/v1/chat/completions", self.base)
    }

    pub(super) fn judge(&self, builder: LanguageModelJudgeBuilder) -> Arc<LanguageModelJudge> {
        builder
            .build_in(&|key| (key == "MAVAI_LLM_ENDPOINT").then(|| self.endpoint()))
            .unwrap()
    }

    pub(super) fn records(&self, model: &str) -> Vec<Value> {
        ureq::get(&format!("{}/__mock/requests", self.base))
            .query("model", model)
            .timeout(Duration::from_secs(5))
            .call()
            .unwrap()
            .into_json()
            .unwrap()
    }
}
