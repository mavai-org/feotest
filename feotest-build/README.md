# feotest-build

Compile a pair of YAML declarations from a Cargo build script. Add this crate as a build dependency and feotest 0.10.0 as a regular dependency. Register the local service type in the build script.

```rust
fn main() -> Result<(), String> {
    feotest_build::compile("contract.yaml", "services.yaml", ("local-echo", "crate::echo"))
}
```

The invoker in your crate takes `&str` and `&mut feotest::controls::Cost` and returns `Result<String, feotest::model::InvokeError>`. This example uses a service with empty configuration, text inputs and one normative raw-text `contains` criterion. Cargo tracks edits to either file. Include the generated module and use its contract and inputs with the normal feotest runner.

```rust
mod generated {
    include!(concat!(env!("OUT_DIR"), "/feotest_contract.rs"));
}

let inputs = generated::inputs();
let result = feotest::ptest::ProbabilisticTest::for_contract(generated::Contract)
    .inputs(&inputs)
    .samples(100)
    .run();
```

The [consumer](tests/consumer) includes the declarations, typed binding and a hand-written comparison contract.

## Compilation model

The compiler translates two declarations together. The services document is the environment in which a contract's service reference is resolved. The build script supplies a second environment, mapping a local service type to a path in the consumer crate. The shorthand above supplies one registration. Build scripts can register additional local factories, transformations and predicates with `compile_with_bindings`.

| Pass | Input → output | Invariant on success |
|---|---|---|
| Parse | YAML data → contract and services syntax trees | Document fields have the supported shapes. Text literals retain their content and input order. An omitted criterion name expands to `criterion-1-contains`. |
| Check and resolve | Both syntax trees and the host registration → `CheckedContract` | The service reference resolves to a definition whose type resolves to the registered invoker. The IR holds that path, the service identity, the typed corpus and the checked criteria. The threshold lies strictly between zero and one. |
| Lower | `CheckedContract` → `syn::File` | The generated contract implements the feotest service interface for the resolved input type and a text response. User text appears in Rust literal positions. The invoker occupies a Rust path position. |
| Compile | Printed Rust module plus the consumer crate → executable | rustc resolves the path in the real host crate and checks assignment to the required function-pointer type. |

### One derivation

For the worked consumer the compiler performs these two lookups:

```text
contract.service = "greeter"
services["greeter"] = { type: "local-echo", configuration: {} }
registration["local-echo"] = crate::echo

resolved service = (name: "greeter", type: "local-echo", invoker: crate::echo)
```

The YAML criterion `{name: polite, threshold: 0.8, contains: hello}` has two distinct meanings. On one delivered text response `y`, the trial passes exactly when `"hello"` is a substring of `y`. Across trials the required pass rate is 0.8. Lowering sends the substring to the native criterion's sample predicate and the rate to `Criterion::meeting().pass_rate(0.8)`. The native runner aggregates those outcomes. Invocation delegates to the resolved function with the original cost account and propagates its result, including delivery errors.

In the checked representation a `ResolvedService` contains a host path and a `Contains` node contains the predicate operand and rate. Their fields are private to semantic analysis and its backend. The backend accepts only the checked representation. It builds Rust syntax with typed splices and prints it with `prettyplease`. rustc provides the final type check because the build script compiles in a separate crate from the user's invoker.

### Verification boundary

The downstream check compares generated and hand-written verdict records. A second, independent comparison compiles six literal predicates and checks eight input responses for each against Python's substring operation. This covers empty strings, case, composed and decomposed Unicode, quotes, backslashes, braces and newlines. It checks the generated name, threshold and input order as well as the trial outcomes. Refusal tests exercise both name lookups and an incompatible host signature. These are executable checks of the translation for the supported subset. They do not establish a formal proof for all inputs.

### What it means to preserve a declaration

Fix an accepted contract, the resolved host binding `f`, and the ordered inputs `x₁ … xₙ`. For each input `xᵢ` the source semantics call `f(xᵢ, cost)`. On delivery of `yᵢ`, the criterion records whether `yᵢ.contains(needle)`. On an invocation error it propagates the error to feotest. The threshold is metadata on the population of trials; it does not participate in the substring comparison.

Each lowering rule has a corresponding obligation. Input literals must survive the round trip in order, including duplicates. The service invocation must call the selected binding once, pass through the same cost account and return its result. The criterion must install the declared rate and perform the stated comparison on the raw reply. Under those conditions a native run given the same sequence of samples and service results receives the same trial outcomes. Timing and other environmental observations are outside that equivalence.

### Views, inputs and configured services

Enable the matching feotest runtime’s `declarative-json` feature for stock JSON, YAML and XML views and the extended deterministic comparisons. JSON and YAML use RFC 9535 JSONPath. XML uses XPath 1.0. The build validates the expression and the generated criterion shares each transformation across checks on a sample. A registered transformation can return a JSON value or an `XmlDocument` for selection, or a domain type consumed by a registered predicate.

Text services keep the `&str` calling convention. For a fixed positional signature, use `Binding::bare("order", "crate::order").with_inputs(Inputs::Positional(&[Scalar::Text, Scalar::Number, Scalar::Boolean]))`. The compiler checks every declared input and emits separate Rust arguments. Use `Inputs::Structured` for a service that handles a mixed corpus. Its invoker receives a `&DeclaredInput` with typed scalars, arguments or ordered message parts. Cargo tracks any file and named-root override involved in building those inputs. The executable embeds the bytes.

Use `Binding::factory` to pass configuration parameters in Rust signature order. Optional parameters get typed defaults via `with_defaults`. The runner applies service pacing and budget controls. To override the built-in text transport, supply a factory with `Binding::language_model_adapter`. That factory receives a typed `ModelConfiguration` and returns an invoker over `&DeclaredInput`. The [offline consumer](tests/phase2/oracle) compiles the shared model declaration and checks its provider, sampling settings, structured output and capabilities using a local function. The expanded surface requires feotest 0.8.0. The basic text consumer also runs against the published feotest 0.7.0.

### Judges

Enable `language-model-judge` on the matching feotest runtime. A text service and its judges can be compiled with `compile_with_bindings("contract.yaml", "services.yaml", &[])`. Cargo resolves the declarations and embeds prompt files during the build. Construct the generated model service with `generated::Contract::new()` at runtime. The default text adapter and the judges read their endpoint and credentials at runtime. A registered model adapter takes precedence and can handle structured or media inputs.

A criterion can name a judge directly. Inside a postcondition list a judge runs in declaration order and can select part of a response. Under an input's `expected` entry it runs only for that input and can receive a rubric. A calibration contract names the judge as its service and supplies exchanges with `input`, `response` and an optional `rubric`. Its ordinary criteria inspect the returned judgement.

A criterion can obtain its comparison operand or judge rubric from the current input entry. For example:

```yaml
criteria:
  - name: answered
    judge: answered
  - name: equivalent
    judge: equivalent
    rubric: {from-input: reference-answer}
inputs:
  - input: When does the gallery open?
    values: {reference-answer: Opening time is 10 am.}
```

In this example the desk receives only the question. The equivalence judge receives the reference answer. Deterministic checks use the same syntax, for example `equals-set: {from-input: passage-ids}` on a selected JSON array. Each occurrence supplies its own values, even when two questions have identical text. Cargo checks every referenced value during the build and tracks files supplying rubric text. Legacy input-level `expected` retains its scoring and applicability and produces one deprecation warning per contract compilation.

The [loopback consumer](tests/judges) compiles the shared declarations, starts mavai-mock-lm 0.1.0 and checks the requests received by the server. Run it with `cargo test --locked --manifest-path feotest-build/tests/judges/Cargo.toml` from the workspace root.
