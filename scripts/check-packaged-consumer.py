"""Run a downstream macro test against candidate packages or the published release."""

import argparse
import json
import subprocess
import tarfile
import tempfile
import tomllib
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def version(manifest):
    with manifest.open("rb") as source:
        return tomllib.load(source)["package"]["version"]


def macro_version_published(candidate):
    with urllib.request.urlopen("https://index.crates.io/fe/ot/feotest-macros", timeout=30) as index:
        return any(json.loads(line)["vers"] == candidate for line in index)


def run_check(directory, published):
    framework = version(ROOT / "Cargo.toml")
    macros = version(ROOT / "feotest-macros/Cargo.toml")
    dependency = f'feotest = "={framework}"'
    patch = ""
    if not published:
        target = directory / "target"
        subprocess.run(
            ["cargo", "package", "--workspace", "--locked", "--no-verify", "--target-dir", target],
            cwd=ROOT, check=True,
        )
        for package in [f"feotest-{framework}", f"feotest-macros-{macros}"]:
            with tarfile.open(target / "package" / f"{package}.crate") as archive:
                archive.extractall(directory, filter="data")
        dependency = f'feotest = {{ path = "feotest-{framework}" }}'
        # Already-published macros are immutable. Use the registry copy whenever it exists.
        if not macro_version_published(macros):
            patch = f'\n[patch.crates-io]\nfeotest-macros = {{ path = "feotest-macros-{macros}" }}\n'

    (directory / "Cargo.toml").write_text(
        '[package]\nname = "feotest-consumer"\nversion = "0.0.0"\nedition = "2024"\n'
        f'\n[dependencies]\n{dependency}\n{patch}'
    )
    (directory / "src").mkdir()
    (directory / "src/lib.rs").write_text(
        """#[cfg(test)]
mod tests {
    #[feotest::probabilistic_test(samples = 50, threshold = 0.80)]
    fn always_passes(_input: &str) -> bool {
        true
    }
}
"""
    )
    subprocess.run(["cargo", "test"], cwd=directory, check=True)
    with (directory / "Cargo.lock").open("rb") as lock:
        packages = tomllib.load(lock)["package"]
    for name, expected in [("feotest", framework), ("feotest-macros", macros)]:
        resolved = [package for package in packages if package["name"] == name]
        if len(resolved) != 1 or resolved[0]["version"] != expected:
            raise ValueError(f"Expected {name} {expected}, resolved {resolved}")
        if published and resolved[0].get("source") != "registry+https://github.com/rust-lang/crates.io-index":
            raise ValueError(f"{name} did not resolve from crates.io")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--published", action="store_true", help="test both exact versions from crates.io")
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        run_check(Path(temp), options.published)
