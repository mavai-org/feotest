"""Run the compiled and native museum consumers against the released loopback server."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile
from urllib.request import urlopen

ROOT = Path(__file__).resolve().parents[1]
PROJECT = ROOT / "feotest-build/tests/judges"
ORACLE = ROOT / "feotest-build/oracle/corpus/decision-judge"


def scenario():
    rules = []
    for label, pattern in [
        ("pass", "sample-pass"), ("fail", "sample-fail"), ("tie", "sample-tie"),
        ("pass", "criterion-pass"), ("fail", "criterion-fail"),
        ("cannot-judge", "legacy-input-undecided"),
        ("pass", "Wann"), ("fail", "Monday"),
    ]:
        probs = dict.fromkeys(("pass", "fail", "cannot-judge"), 0.1)
        winner = "fail" if label == "tie" else label
        if label == "tie":
            probs.update({"pass": 0.45, "fail": 0.45})
        else:
            probs[winner] = 0.8
        answer = {"type": "choice", "choice": winner, "confidence": probs[winner],
                  "probabilities": probs}
        rules.append({"when": {"user-matches": pattern}, "answer": {"json": {"agreement": answer}}})
    return {"format": "mavai-mock-lm/1", "models": {
        "mock/museum-v1": {"rules": rules},
        "mock/language": {"rules": [{"answer": {"json": {"reasoning": "Fixture language failure", "verdict": "fail"}}}]},
    }}


def run(mock, records):
    assert subprocess.check_output([mock, "--version"], text=True).strip() == "mavai-mock-lm 0.2.0"
    subprocess.run(["cargo", "build", "--locked", "--bin", "choice"], cwd=PROJECT, check=True)
    metadata = subprocess.check_output(["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=PROJECT)
    exe = Path(json.loads(metadata)["target_directory"]) / "debug/choice"
    config = records / "scenario.yaml"
    config.write_text(json.dumps(scenario()))
    with subprocess.Popen([mock, "--config", str(config)], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, text=True) as server:
        try:
            endpoint = server.stdout.readline().strip()
            assert endpoint.startswith("http://127.0.0.1:")
            identity = json.loads((ORACLE / "identity.json").read_text())["effective"]
            env = {"MAVAI_SYSTEM_ONE_PROFILES": json.dumps({"fixture": {
                      "url": endpoint + "/v1/systemone", "deployment": identity["deployment"],
                      "model-revisions": {"mock/museum-v1": identity["revision"]}}}),
                   "MAVAI_LLM_ENDPOINT": endpoint + "/v1/chat/completions"}
            subprocess.run([exe, records], env=env, check=True)
            with urlopen(endpoint + "/__mock/requests", timeout=5) as response:
                requests = [r["body"] for r in json.load(response)]
            expected = json.loads((ORACLE / "requests.json").read_text())
            for i, req in zip([0, 3] * 3, requests[:6], strict=True):
                assert req == dict(expected[i]["request"], model="mock/museum-v1")
            ordered = [json.loads(req["state"])["rubric"] for req in requests[6:12]]
            assert ordered == ["criterion-fail", "criterion-pass", "criterion-pass",
                               "legacy-input-undecided", "criterion-pass", "criterion-pass"], ordered
            print(f"Verified native and generated requests; {len(requests)} loopback calls")
        finally:
            server.terminate()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mock", default="mavai-mock-lm")
    parser.add_argument("--records", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as scratch:
        out = args.records or Path(scratch)
        out.mkdir(parents=True, exist_ok=True)
        run(args.mock, out.resolve())
