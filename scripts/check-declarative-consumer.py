"""Exercise Cargo's build and rebuild paths in an independent Rust consumer."""

import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

COMPILER = Path(__file__).resolve().parents[1] / "feotest-build"
FIXTURE = COMPILER / "tests" / "consumer"


def run(directory, args, *, rejection=None):
    result = subprocess.run(args, cwd=directory, capture_output=True, text=True)
    if rejection:
        if result.returncode == 0 or not all(text in result.stderr for text in rejection):
            raise AssertionError(f"Expected {rejection} from {args}\n{result.stderr}")
    elif result.returncode:
        raise RuntimeError(result.stderr)
    return result.stdout.strip()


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

    main = consumer / "src/main.rs"
    main.write_text(main.read_text() + "\nfn wrong_signature(_: u32) -> bool { true }\n")
    build = consumer / "build.rs"
    build.write_text(build.read_text().replace("crate::echo", "crate::wrong_signature"))
    run(consumer, cargo, rejection=["mismatched types", "wrong_signature"])
    print("Passed native parity, both YAML rebuilds, standalone execution and Rust binding rejection.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temporary:
        check(Path(temporary))
