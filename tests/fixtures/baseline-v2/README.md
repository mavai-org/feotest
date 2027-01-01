# Baseline v2 conformance inputs

The source release is mavai-R v0.17.7 at a9ec69ec72180e69b037eb89be1010d6a6eb674b.
The interchange ZIP has SHA-256 `52a2834c3a47114f5237e8241582527403903ecedff502ed43809fa8f02681c3`.
The released schema in `tests/conformance/interchange/mavai-baseline-2.schema.json`
has SHA-256 `b3f2e37d8046f774469b3ea9f0866ceef2b35ebea44a5548990ab52f027a5097`.
The runtime validator uses this local schema with external retrieval disabled.

The Rust suite reads all 28 rows of the released `judge-bindings/selection.json`.
The YAML files here include the eight positive records, the v1 museum control,
and intentionally invalid documents. Keep these input bytes unchanged.
The ten files under `exports/` are original PUnit exports. The suite checks
their SHA-256 digests against `exports.sha256` before reading them.
The test contract supplies the archived fixture corpus identifiers independently
of the selected candidate and uses only local, deterministic judges.

Run the Rust integration suite with `cargo test --locked --offline --test baseline_v2`.
To independently verify the source data, run both commands in the extracted ZIP.

```sh
python3 -B scripts/judge_bindings/replay.py
python3 -B scripts/judge_bindings/check_invariants.py
```

To reproduce the candidate files, point PYTHONPATH at the extracted
`scripts/judge_bindings` directory and run the following in this directory.
The v1 museum control and selection JSON are copied directly from the release.

```python
from pathlib import Path
from replay import records, edited
import check_invariants as cases

for name, raw in records.items():
    Path(f"{name}.yaml").write_bytes(raw)
for index, (source, mutation, reason) in enumerate(cases.bad):
    Path(f"bad-{index}-{reason}.yaml").write_bytes(edited(source, mutation))
Path("unicode.yaml").write_bytes(edited("java", cases.unicode_sites))
```
