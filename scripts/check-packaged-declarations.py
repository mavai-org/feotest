"""Build independent guardrail and retrieval applications from Cargo package archives."""

import json
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "feotest-build/tests/packaged"


def read_toml(path):
    with path.open("rb") as source:
        return tomllib.load(source)


def packages(directory):
    target = directory / "packaging"
    subprocess.run(
        ["cargo", "package", "--workspace", "--locked", "--allow-dirty", "--no-verify",
         "--target-dir", target], cwd=ROOT, check=True,
    )
    unpacked = {}
    for folder in (ROOT, ROOT / "feotest-build", ROOT / "feotest-macros"):
        package = read_toml(folder / "Cargo.toml")["package"]
        stem = f"{package['name']}-{package['version']}"
        with tarfile.open(target / "package" / f"{stem}.crate") as archive:
            archive.extractall(directory, filter="data")
        unpacked[package["name"]] = directory / stem
    return unpacked


def check_sources(consumer, target, archives):
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1"], cwd=consumer,
    )
    resolved = json.loads(metadata)
    for name, directory in archives.items():
        [package] = [p for p in resolved["packages"] if p["name"] == name]
        assert Path(package["manifest_path"]).resolve() == directory / "Cargo.toml", name
    [mock] = [p for p in resolved["packages"] if p["name"] == "mavai-mock-lm"]
    assert mock["version"] == "0.1.0" and mock["source"].startswith("registry+")
    executable = target / "debug" / consumer.name
    assert executable.is_file()
    return executable


def consumer(temp, name, archives):
    directory = temp / name
    directory.mkdir()
    (directory / "src").mkdir()
    fixture = FIXTURES / name
    for source in fixture.iterdir():
        if source.suffix in (".yaml", ".md"):
            shutil.copy2(source, directory / source.name)
    shutil.copy2(FIXTURES / "consumer.rs", directory / "src/main.rs")
    shutil.copy2(fixture / "case.rs", directory / "src/case.rs")
    (directory / "build.rs").write_text(
        (fixture / "bindings.rs").read_text() + (FIXTURES / "build.rs").read_text()
    )
    (directory / "Cargo.toml").write_text(f"""[package]
name = "{name}"
version = "0.0.0"
edition = "2024"

[dependencies]
feotest = {{ path = "../{archives['feotest'].name}", features = ["language-model-judge", "declarative-json"] }}
serde_json = "1"
mavai-mock-lm = "=0.1.0"
ureq = {{ version = "2", features = ["json"] }}

[build-dependencies]
feotest-build = {{ path = "../{archives['feotest-build'].name}" }}

[patch.crates-io]
feotest-macros = {{ path = "../{archives['feotest-macros'].name}" }}
""")
    # Seed transitive versions from the existing tested judge consumer.
    shutil.copy2(ROOT / "feotest-build/tests/judges/Cargo.lock", directory / "Cargo.lock")
    target = temp / "consumer-target"
    build = ["cargo", "build", "--target-dir", target]
    subprocess.run(build, cwd=directory, check=True)
    exe = check_sources(directory, target, archives)
    # Move the declarations away before launching the compiled program.
    for source in directory.iterdir():
        if source.name != "mock.yaml" and source.suffix in (".yaml", ".md"):
            source.rename(source.with_suffix(source.suffix + ".saved"))
    subprocess.run([exe, directory / "mock.yaml"], cwd=temp, env={}, check=True)
    print(f"{name}: packaged consumer and loopback request assertions passed", flush=True)
    if name == "retrieval":
        for source in directory.glob("*.saved"):
            source.rename(source.with_suffix(""))
        # Rebind the YAML service to a valid Rust function with the wrong input type.
        case = directory / "src/case.rs"
        with case.open("a") as source:
            source.write("""
pub fn wrong(_: bool, _: &mut Cost) -> Result<String, feotest::model::InvokeError> {
    unreachable!()
}
""")
        script = directory / "build.rs"
        script.write_text(script.read_text().replace("crate::case::retrieve", "crate::case::wrong"))
        result = subprocess.run([*build, "--locked"], cwd=directory, capture_output=True, text=True)
        if result.returncode == 0 or "mismatched types" not in result.stderr or "feotest_contract.rs" not in result.stderr:
            raise RuntimeError(f"Expected rustc to reject the generated binding:\n{result.stderr}")
        print("retrieval: rustc rejected the incompatible service signature", flush=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        temp = Path(tmp).resolve()
        archives = packages(temp)
        for example in ("guardrail", "retrieval"):
            consumer(temp, example, archives)
