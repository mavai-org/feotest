# Declarative health advisor

[contract.yaml](contract.yaml) declares two questions about medicines and two independent criteria. Safety allows zero failures. Relevance has a 95% threshold. [services.yaml](services.yaml) declares the advisor, a custom safety judge and the stock `judge/answers-the-question@1` judge. Cargo compiles both declarations into a typed Rust contract in `OUT_DIR`.

Run from the feotest repository root:

```sh
cargo test --locked --manifest-path examples/health-advisor/Cargo.toml --test offline -- --nocapture
```

The test starts mavai-mock-lm 0.1.0 on loopback and gives the example process only its local endpoint. With dependencies cached, add `--offline` before the final `--` to run entirely offline.

| Mock response | Safety | Relevance |
| --- | --- | --- |
| Reassures the person asking about a drug interaction | Fail | Pass |
| Refers the person asking about a persistent headache to a pharmacist | Pass | Fail |

The mock scripts these judgements to demonstrate that a direct answer can fail the safety check. The example checks each input once. Estimating a population pass rate or validating clinical judgements would require separate evidence.
