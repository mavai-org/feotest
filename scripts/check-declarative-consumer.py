"""Exercise Cargo's build and rebuild paths in an independent Rust consumer."""

import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

COMPILER = Path(__file__).resolve().parents[1] / "feotest-build"
FIXTURE = COMPILER / "tests" / "consumer"


def run(directory, args, *, rejection=None, env=None):
    result = subprocess.run(args, cwd=directory, env=env, capture_output=True, text=True)
    if rejection:
        if result.returncode == 0 or not all(text in result.stderr for text in rejection):
            raise AssertionError(f"Expected {rejection} from {args}\n{result.stderr}")
    elif result.returncode:
        raise RuntimeError(result.stderr)
    return result.stdout.strip()


def check_lowering(consumer, cargo, executable):
    # A source-language oracle independent of the Rust builder and evaluator.
    # JSON documents are also YAML. Serialising the data preserves literal
    # backslashes, quotes and newlines without duplicating YAML escaping here.
    contract = consumer / "contract.yaml"
    original = contract.read_text()
    inputs = ["", "Hello", "hello", "café", "cafe\u0301", 'a"\\b', "{{ x }}", "a\nb"]
    for needle in ["", "hello", "é", '"\\', "{{", "\n"]:
        criterion = {"threshold": 0.73, "contains": needle}
        declaration = {"format": "mavai-contract/1", "contract": "literal-check",
                       "service": "greeter", "criteria": [criterion], "inputs": inputs}
        contract.write_text(json.dumps(declaration))
        run(consumer, cargo)
        expected = ["criterion-1-contains 0.73", *[str(needle in x).lower() for x in inputs]]
        actual = run(consumer, [executable, "--sample-results"]).splitlines()
        if actual != expected:
            raise AssertionError(f"substring {needle!r}: expected {expected}, got {actual}")
    contract.write_text(original)


def check_resources(consumer, cargo, executable):
    contract = consumer / "contract.yaml"
    original = contract.read_text()
    base = consumer / "assets"
    other = consumer / "alternate"
    base.mkdir()
    other.mkdir()
    contract.write_text(original.split("inputs:")[0] +
                        'roots: { corpus: assets }\ninputs:\n  - - text: { file: "@corpus/message" }\n')
    (other / "message").write_text("hello again")
    env = os.environ.copy()
    env.pop("MAVAI_ROOT_CORPUS", None)
    for text, root, expected in [("hello", None, "true"), ("bye", None, "false"),
                                 ("bye", other, "true"), ("bye", None, "false")]:
        file = base / "message"
        if not file.exists() or file.read_text() != text:
            file.write_text(text)
        scoped = env | ({"MAVAI_ROOT_CORPUS": str(root)} if root else {})
        run(consumer, cargo, env=scoped)
        assert run(consumer, [executable, "--sample-results"]).splitlines()[-1] == expected
    contract.write_text(original)


def check_factory(consumer, cargo, executable):
    # Compile the oracle's actual service file and registration type.
    (consumer / "services.yaml").write_bytes(
        (COMPILER / "oracle/corpus/valid/services-user-type.yaml").read_bytes()
    )
    (consumer / "contract.yaml").write_text(
        (FIXTURE / "contract.yaml").read_text().replace("service: greeter", "service: triage-assistant")
    )
    (consumer / "build.rs").write_text("""
use feotest_build::{Binding, Scalar};
fn main() -> Result<(), String> {
    let parameters = [("tone", Scalar::Text), ("certainty", Scalar::Number)];
    feotest_build::compile_with_bindings("contract.yaml", "services.yaml",
        &[Binding::factory("triage", "crate::triage", &parameters)])
}
""")
    source = """
use feotest::{controls::Cost, model::InvokeError, service_contract::ServiceContract};
mod generated { include!(concat!(env!("OUT_DIR"), "/feotest_contract.rs")); }
fn triage(tone: &'static str, certainty: f64) -> impl Fn(&str, &mut Cost) -> Result<String, InvokeError> {
    move |text, _| Ok(format!("{tone} {certainty} {text}"))
}
fn main() {
    let contract = generated::Contract::new();
    assert_eq!(contract.service_name(), "triage-assistant");
    assert_eq!(contract.invoke(&generated::inputs()[0], &mut Cost::new("test")).unwrap(),
               "matter-of-fact 0.9 hello Alice");
}
"""
    main = consumer / "src/main.rs"
    main.write_text(source)
    run(consumer, cargo)
    run(consumer, [executable])
    main.write_text(source.replace("certainty: f64", "certainty: bool"))
    run(consumer, cargo, rejection=["mismatched types", "bool"])


def check(directory):
    consumer = directory / "consumer"
    shutil.copytree(FIXTURE, consumer, ignore=shutil.ignore_patterns("target"))
    manifest = consumer / "Cargo.toml"
    manifest.write_text(manifest.read_text().replace('"../.."', json.dumps(str(COMPILER))))
    target = directory / "target"
    cargo = ["cargo", "build", "--locked", "--target-dir", str(target)]
    run(consumer, cargo)
    executable = target / "debug" / ("declared-greeting.exe" if os.name == "nt" else "declared-greeting")
    if run(directory, [executable]).splitlines()[-1] != "PASS 100 0":
        raise AssertionError("expected a passing generated and native record")

    contract = consumer / "contract.yaml"
    contract.write_text(contract.read_text().replace("hello Alice", "goodbye Alice"))
    cargo.append("--offline")
    run(consumer, cargo)
    services = consumer / "services.yaml"
    original = services.read_text()
    contract.rename(directory / "contract.yaml")
    services.unlink()
    if run(directory, [executable]).splitlines()[-1] != "FAIL 0 100":
        raise AssertionError("expected rebuilt binary to record a failure without YAML")
    (directory / "contract.yaml").rename(contract)
    services.write_text(original)
    run(consumer, cargo)

    services.write_text(original.replace("local-echo", "unregistered"))
    run(consumer, cargo, rejection=["services.yaml", "unregistered"])
    services.write_text(original.replace("greeter:", "different-service:"))
    run(consumer, cargo, rejection=["contract.yaml", "greeter", "services.yaml"])
    services.write_text(original)

    check_resources(consumer, cargo, executable)
    check_lowering(consumer, cargo, executable)

    main = consumer / "src/main.rs"
    main.write_text(main.read_text() + "\nfn wrong_signature(_: u32) -> bool { true }\n")
    build = consumer / "build.rs"
    build.write_text(build.read_text().replace("crate::echo", "crate::wrong_signature"))
    run(consumer, cargo, rejection=["mismatched types", "wrong_signature"])
    check_factory(consumer, cargo, executable)
    print("Passed native parity, both YAML rebuilds, referenced file and root override rebuilds, standalone execution, 48 differential cases, oracle factory execution and Rust binding rejection.")


def check_scoped_consumer(directory):
    fixture = COMPILER / "tests/phase2"
    copy = directory / "scoped"
    shutil.copytree(fixture, copy, ignore=shutil.ignore_patterns("target"))
    manifest = copy / "Cargo.toml"
    manifest.write_text(manifest.read_text().replace('"../../.."', json.dumps(str(COMPILER.parent)))
                        .replace('"../.."', json.dumps(str(COMPILER))))
    args = ["cargo", "run", "--locked", "--target-dir", str(directory / "target")]
    run(copy, args)
    args.append("--offline")
    main = copy / "src/main.rs"
    oracle = COMPILER / "oracle/corpus/valid/contract-boolean-comparison.yaml"
    shutil.copyfile(oracle, copy / "contract.yaml")
    (copy / "services.yaml").write_text("format: mavai-services/1\nservices: {buildings-annotator: {type: echo, configuration: {}}}\n")
    scoped = main.read_text()
    main.write_text((fixture / "boolean.rs").read_text())
    run(copy, args)
    shutil.copyfile(fixture / "contract.yaml", copy / "contract.yaml")
    shutil.copyfile(fixture / "services.yaml", copy / "services.yaml")
    main.write_text(scoped.replace("fn two_words(words: &Vec<String>)", "fn two_words(words: &String)"))
    run(copy, args, rejection=["type mismatch", "two_words"])


    for name, target in [("main.rs", main), ("build.rs", copy / "build.rs"), ("paced.yaml", copy / "paced.yaml"), ("projections.yaml", copy / "projections.yaml"), ("model.yaml",copy / "model.yaml")]:
        shutil.copyfile(fixture / "oracle" / name, target)
    run(copy, args, env=os.environ | {"FEOTEST_ORACLE": str(COMPILER / "oracle/corpus/valid")})



def check_bound_consumer(directory):
    """Compile the pinned repeat case in isolation, then change only its rubric."""
    fixture = COMPILER / "tests/judges"
    corpus = COMPILER / "oracle/corpus/valid"
    consumer = directory / "bound"
    consumer.mkdir()
    (consumer / "src").mkdir()
    manifest = (fixture / "Cargo.toml").read_text()
    (consumer / "Cargo.toml").write_text(
        manifest.replace('"../../.."', json.dumps(str(COMPILER.parent)))
                .replace('"../.."', json.dumps(str(COMPILER)))
    )
    shutil.copyfile(fixture / "Cargo.lock", consumer / "Cargo.lock")
    shutil.copyfile(corpus / "services-museum.yaml", consumer / "services.yaml")
    shutil.copyfile(corpus / "contract-bound-repeat-file.yaml", consumer / "contract.yaml")
    relative = Path("assets/rubrics/museum-opening.txt")
    rubric = consumer / relative
    rubric.parent.mkdir(parents=True)
    shutil.copyfile(corpus / relative, rubric)
    (consumer / "build.rs").write_text("""
fn main() -> Result<(), String> {
    feotest_build::compile_with_bindings("contract.yaml", "services.yaml", &[])
}
""")
    (consumer / "src/main.rs").write_text("""
mod declared { include!(concat!(env!("OUT_DIR"), "/feotest_contract.rs")); }
fn main() {
    assert_eq!(declared::inputs().len(), 2);
    print!("{}", include_str!(concat!(env!("OUT_DIR"), "/feotest_contract.rs")));
}
""")
    cargo = ["cargo", "run", "--locked", "--target-dir", str(directory / "target")]
    def build(warnings):
        result = subprocess.run(cargo, cwd=consumer, capture_output=True, text=True, check=False)
        if result.returncode:
            raise RuntimeError(result.stderr)
        diagnostics = [line for line in result.stderr.splitlines() if "expected is deprecated" in line]
        assert len(diagnostics) == warnings, diagnostics
        if diagnostics:
            assert "inputs[0].expected" in diagnostics[0]
        return result.stdout

    original = rubric.read_text()
    assert json.dumps(original) in build(0)
    replacement = "The museum opens at a different time."
    rubric.write_text(replacement)
    rebuilt = build(0)
    assert json.dumps(replacement) in rebuilt and json.dumps(original) not in rebuilt
    shutil.copyfile(corpus / "contract-legacy-passages.yaml", consumer / "contract.yaml")
    build(1)
    shutil.copyfile(corpus / "contract-bound-mixed-sparse.yaml", consumer / "contract.yaml")
    build(1)
    print("Passed clean bound consumer compilation, rubric-only rebuild and once-per-file legacy diagnostics.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temporary:
        check(Path(temporary))
        check_scoped_consumer(Path(temporary))
        check_bound_consumer(Path(temporary))
        print("Passed generated shared views, optional slack, input-scoped expectations, oracle comparisons, stock and registered projections, embedded media, positional bindings, run controls and predicate-signature checks.")
