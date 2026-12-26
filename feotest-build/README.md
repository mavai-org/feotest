# feotest-build

Compile a pair of YAML declarations from a Cargo build script. Add this crate as a build dependency and feotest 0.7.0 as a regular dependency. Register the local service type in the build script.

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
| Check and resolve | Both syntax trees and the host registration → `TextContract` | The service reference resolves to a definition whose type resolves to the registered invoker. The IR holds that path, the service identity, the ordered text corpus and the checked normative substring criterion. The threshold lies strictly between zero and one. |
| Lower | `TextContract` → `syn::File` | The generated contract implements the text-to-text feotest interface. User text appears in Rust literal positions. The invoker occupies a Rust path position. |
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

### Stock JSON views

With the matching feotest runtime, enable its `declarative-json` feature to use `transforms: {doc: json}`. The compiler validates each JSONPath during the build. The generated criteria parse the response on first use and reuse that view for the sample. A JSON boolean check such as `{in: doc, path: "$.items[*].available", is: true}` requires every selected value to be the boolean true. An empty selection fails this check. The `is-null` form accepts null or absence. String forms project scalar JSON values to text, except that `not-equals` requires a string. The consumer suite runs the oracle's boolean-comparison contract through this interface.
