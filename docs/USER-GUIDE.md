# feotest User Guide

## For Rust developers who take quality seriously

Rust developers have earned a reputation for caring deeply about correctness.
The language itself demands it — the borrow checker, the type system, the
`Result`/`Option` discipline, the culture of `cargo clippy` and `#[deny(warnings)]`.
Where other ecosystems tolerate runtime surprises, Rust developers build systems
that are correct by construction.

This commitment to quality extends naturally to testing. Rust's testing
ecosystem is among the best available: `cargo test` for unit and integration
testing, `proptest` and `quickcheck` for property-based testing, `criterion` for
benchmarking, `rstest` for parameterised tests, and `cargo-nextest` for fast
parallel execution. These tools are excellent at what they do.

But there is a class of system that none of these tools were designed for.

## The gap

An LLM-backed service may return valid JSON on 94 of 100 calls and malformed
output on the remaining 6. A recommendation engine may produce relevant results
95% of the time and irrelevant ones 5% of the time. A classifier may agree with
human labels on 88% of inputs. These systems are not broken — they are
**stochastic**. Their quality is not a binary property of a single execution but
a statistical property of behaviour observed over many executions.

Today, Rust developers testing such systems face an uncomfortable choice:

- **Ignore the non-determinism** — write a single assertion and hope it passes.
  When it doesn't, mark the test `#[ignore]` or add a retry loop.
- **Use ad hoc thresholds** — hard-code "must pass 90% of the time" with no
  statistical justification for why 90% and not 85% or 95%.
- **Avoid testing altogether** — accept that the stochastic component is
  untestable and test only the deterministic scaffolding around it.

None of these approaches meet the standard of engineering discipline that Rust
developers apply everywhere else.

`feotest` closes this gap. It provides a principled framework for testing
stochastic services — one that models repeated trials explicitly, applies
established statistical inference methods, and produces verdicts grounded in
confidence bounds rather than guesswork. It complements, rather than competes
with, the existing Rust testing ecosystem by addressing the specific problem of
non-determinism with the rigour that Rust developers expect.

---

## Part 1: Core concepts

### Bernoulli trials

`feotest` models each service invocation as a **Bernoulli trial**: an experiment
with exactly two outcomes — success or failure — as defined by a **service
contract**. A sequence of independent trials with a common success probability
forms a Bernoulli process.

This is the foundational model for stochastic service quality. The question it answers is: "Does this service meet a binary quality threshold with statistical confidence?" The framework also assesses a second dimension — **latency** — where per-percentile thresholds (p50, p90, p95, p99) are declared on the contract or derived from baselines and evaluated alongside pass-rate verdicts, producing multi-dimensional assessments of service reliability (see [Part 5](#latency-commitments)).

### Service contracts

A service contract is the named unit of work under test: it knows how to invoke the service and how to judge each response. You author one by implementing the `ServiceContract` trait — one `impl` block defines the whole thing.

```rust
use feotest::controls::Cost;
use feotest::criteria::{Criteria, Criterion};
use feotest::model::{ContractViolation, InvokeError};
use feotest::service_contract::ServiceContract;

struct TranslationService;

impl ServiceContract for TranslationService {
    type Input = String;
    type Output = String;

    fn id(&self) -> &str {
        "translation-service"
    }

    fn invoke(&self, input: &String, _cost: &mut Cost) -> Result<String, InvokeError> {
        // Call your service and return its raw response — malformed or not.
        Ok(my_service_call(input))
    }

    fn criteria(&self) -> Criteria<String> {
        Criteria::of([Criterion::meeting()
            .pass_rate(0.95)
            .name("valid-json")
            .satisfies("response is valid JSON", |response: &String| {
                if response.starts_with('{') {
                    Ok(())
                } else {
                    Err(ContractViolation::new("format", "not JSON"))
                }
            })
            .build()])
    }
}
```

The required members are:

- **`Input` / `Output`** — the type fed to each invocation and the raw response type the service returns.
- **`id`** — a unique identifier, used in spec filenames, reports, and CLI output.
- **`invoke`** — invokes the service once and returns its raw response. It returns `Ok(output)` whenever *any* response comes back, well-formed or malformed. When nothing usable comes back it returns an `InvokeError`: `InvokeError::Undelivered`, carrying the delivery cause (a 429, a 5xx, a timeout, an unreachable endpoint), is a failed sample and the run goes on; `InvokeError::Defect`, for a service that cannot be used as configured, aborts the run. `?` on a `Defect` or an `Undelivered` converts to the matching variant.
- **`criteria`** — the acceptance criteria that judge each response. Each criterion is a named check built from postconditions — closures that inspect the response and return `Ok(())` on success or `Err(ContractViolation)` on failure.

Every criterion is judged **independently** on every sample's response — there is no short-circuit across criteria — yielding a pass rate per criterion. A sample counts as a composite success only when every criterion passes. Within a single criterion every postcondition is checked, in declaration order, and each failure is recorded and counted in that criterion's failure distribution.

Optional members add warm-up (`warmup`), covariate declarations (`covariates` / `resolve_covariates`), a golden-dataset reference (`expected`), a human-readable `description`, and a latency commitment (`latency`) — see [Part 5](#part-5-service-contracts-in-depth).

A contract violation is not a software defect. It is a legitimate statistical observation: the service was invoked correctly, but its output did not meet the criteria. This distinction is fundamental. A panic (a defect) must abort the run. A contract violation (a trial outcome) must be counted and analysed.

### Verdicts

A **verdict** is the outcome of a probabilistic test:

| Verdict | Meaning |
|---|---|
| **Pass** | Against a baseline: no statistically significant degradation. Against a requirement: the evidence demonstrates it — under smoke intent, no evidence that the service falls short of it. |
| **Fail** | Against a baseline: evidence of degradation — the call to action. Against a requirement: compliance was not demonstrated — under smoke intent, evidence that the service falls short of it. |
| **Inconclusive** | The data cannot decide (covariate misalignment, too few successful latencies, no latency threshold at this size). |

A verdict is not based on whether individual trials succeeded or failed. Each
criterion is decided by a versioned **decision rule** of the Statistical
Companion (methodology 1.7.1), at its **confidence level**; the test's verdict
composes the criteria with any latency constraints by one structural rule —
PASS if every one passes, FAIL if any fails, INCONCLUSIVE otherwise — and
names what decided a FAIL or an INCONCLUSIVE. Both dimensions are enforced
unless the run makes one advisory
([Enforced and advisory assertions](#enforced-and-advisory-assertions)), and
the test's verdict composes the enforced ones only. A test can have failing
trials and still produce a Pass verdict — because the failure rate is within
the expected range.

A configuration that cannot support its claim is **refused** before any sample
runs (see [Part 4](#part-4-test-intent)). A refused test has no verdict: its
record carries the configuration errors instead, and the test fails.

### Thresholds

Every probabilistic test requires a threshold: the minimum pass rate the service
must achieve. Thresholds can come from two sources:

- **Empirical** — derived from a measurement experiment
  (`Criterion::empirical().pass_rate()`). The test is decided by
  `regression/fisher`: the one-sided Fisher exact test of the test's successes
  against the baseline's, expressed as an integer **cutoff** derived from the
  baseline's counts at the test's own size. The test passes when at least that
  many samples succeed. This is the measure-then-test workflow.

- **Normative** — specified by an SLA, SLO, or policy
  (`Criterion::meeting().pass_rate(0.99)`). The rate is a requirement, decided
  by `compliance/exact-binomial`: the test passes when at least the smallest
  count the exact one-sided binomial test accepts succeeds — when the evidence
  demonstrates the requirement. No baseline measurement is needed.

The framework records the **origin** of each threshold (`Sla`, `Slo`, `Policy`,
`Empirical`, `Unspecified`) with the criterion it belongs to. The Wilson score
interval is still reported beside each verdict, as descriptive context; no rule
decides with it.

---

## Part 2: The measure-then-test workflow

This is the recommended workflow for services where no contractual threshold
exists. It produces a threshold that is grounded in empirical evidence rather
than guesswork.

### Step 1: Explore (optional)

Before committing to a configuration (model, temperature, prompt), run an **explore experiment** to compare candidates. The experiment is defined by a list of **factors** — one per configuration — and a **factory** that constructs a service contract instance from each factor. The framework walks the factors, builds the corresponding instance, and lets the contract's own `invoke` and `criteria` drive a fixed number of trials against it.

```rust
use feotest::experiment::ExploreExperiment;
use std::fmt;

// The factor: what varies between configurations. Its `Display` impl
// supplies the configuration name used in reports and output filenames.
#[derive(Clone)]
struct ModelChoice { model: &'static str }
impl fmt::Display for ModelChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.model)
    }
}

// The service contract: what the factory produces from each factor.
// `MyService` implements `ServiceContract` as shown in Part 1, using
// `self.model` inside `invoke`.
let factors = vec![
    ModelChoice { model: "model-a" },
    ModelChoice { model: "model-b" },
];
let inputs = vec!["Add 2 apples".to_string(), "Remove the milk".to_string()];

let result = ExploreExperiment::builder()
    .service_contract_id("my-service")
    .factors(factors)
    .service_contract(|f: &ModelChoice| MyService::new(f.model))
    .samples_per_config(20)
    .inputs(&inputs)
    .build()
    .run();

for config in result.configs() {
    let rate = config.execution().summary().observed_pass_rate();
    println!("{}: {:.1}%", config.name(), rate * 100.0);
}
```

Because there is exactly one factory, every instance compared in the
experiment is by construction a variant of the same service contract —
the "one service contract, many configurations" principle is guaranteed
structurally, not by convention.

Explore experiments use small sample sizes (10–20 per configuration).
They are not statistically rigorous — they are for rapid filtering.

### Step 2: Measure

Once you have chosen a configuration, run a **measure experiment** to establish a statistical baseline:

```rust
use feotest::experiment::MeasureExperiment;

let inputs = standard_instructions();

let result = MeasureExperiment::builder()
    .service_contract_id("my-service")
    .service_contract(|| MyService)
    .samples(1000)
    .inputs(&inputs)
    .experiment_id("baseline-v1")
    .baseline_dir("specs")
    .build()
    .run();

let spec = result.spec();
println!("Observed rate:     {:.4}", spec.statistics.success_rate.observed);
println!("Derived threshold: {:.4}", spec.requirements.min_pass_rate);
```

The API mirrors `ExploreExperiment` and `OptimizeExperiment`: `.service_contract_id(...)` names the thing being measured and `.service_contract(...)` takes a factory that builds the instance; the contract's own `invoke` and `criteria` drive each sample. Measure's factory takes no arguments — there's no factor to vary, unlike explore and optimize.

`baseline_dir` sets the output directory for the spec YAML; the default
is `tests/baselines`. For more control (e.g., a pre-configured
`SpecResolver`), use `.spec_resolver(resolver)` instead.

The measure experiment runs a large number of samples (1000+ recommended) and
writes a **baseline spec** to a YAML file: the counts per criterion, the
successful latencies, and a descriptive Wilson interval. A test derives its own
cutoff from the baseline's counts at the test's own size, so the baseline must
be at least as large as any test that consumes it — measure generously.

### Step 3: Test

Run a **probabilistic test** that compares current behaviour against the baseline:

```rust
use feotest::ptest::ProbabilisticTest;
use feotest::ptest::builder::ThresholdApproach;
use feotest::spec::SpecResolver;

let inputs = standard_instructions();

let result = ProbabilisticTest::for_contract(MyService)
    .inputs(&inputs)
    .approach(ThresholdApproach::SampleSizeFirst {
        samples: 100,
        confidence: 0.95,
    })
    .spec_resolver(SpecResolver::with_dir("specs"))
    .run();

assert!(result.passed());
```

The test loads the baseline spec, derives each baseline-derived criterion's
`regression/fisher` cutoff at the test's size, runs the configured number of
samples, and decides each criterion by its rule.

The contract is invoked on the inputs you pass to `.inputs(...)`, cycled in
list order, one input per sample. **Do not sort your inputs** by difficulty or
by any other characteristic: inputs are cycled in list order, so a run that
covers only part of a sorted list measures a different mix from its baseline.

---

## Part 3: The operational approaches

### Threshold-first

"The pass rate must be at least X. Run N samples and tell me whether the
evidence demonstrates it."

```rust
.approach(ThresholdApproach::ThresholdFirst {
    samples: 100,
    min_pass_rate: 0.95,
})
```

Use this when the threshold comes from an SLA, SLO, or policy document, declared
on the criterion (`Criterion::meeting().pass_rate(0.95)`); each criterion is
decided by its own rule, and `min_pass_rate` is the run's early-termination
floor. Against a baseline, the report also discloses the **implied alpha** of
the cutoff `⌈min_pass_rate · samples⌉` under `regression/fisher` — the level at
which that cutoff is the rule's own — flagged unsound above 0.20.

### Sample-size-first

"I have budget for N samples. Tell me whether the service has degraded from its
baseline at confidence C."

```rust
.approach(ThresholdApproach::SampleSizeFirst {
    samples: 100,
    confidence: 0.95,
})
.spec_resolver(resolver)  // baseline spec required
```

Use this for the empirical measure-then-test workflow. The framework loads the
baseline spec and derives each criterion's Fisher cutoff at the test's size and
the given confidence. The report states what the design can detect: the size at
the assumed common rate, and the minimum detectable degradation (the drop the
design catches with 80% power). This is the most common approach for
LLM-backed services where no SLA exists.

### Confidence-first and risk-driven

"I need to catch a drop to a given rate with 80% power. Tell me how many
samples I need."

```rust
.approach(ThresholdApproach::RiskDriven {
    design_alternative_rate: 0.93,
    confidence: 0.95,
    target_power: 0.80,
})
.spec_resolver(resolver)  // baseline spec required
```

The **design alternative rate** is the true rate at which the test must reach
its target power — a design input, not a tolerance: the test still flags any
degradation from the baseline it can see. The framework sizes the test by
**resolved sizing** against the observed baseline: the smallest sample count
from which the power stays at or above the target for every larger test up to
the baseline's size (power is a sawtooth in the sample count, so the first size
that reaches it is not enough). With several baseline-derived criteria, each is
sized against its own baseline and the largest requirement governs.
`ConfidenceFirst { confidence, min_detectable_effect, power }` is the same
sizing with the design alternative rate stated as a drop below each baseline.

A baseline too small for the design is refused (`BASELINE_TOO_SMALL`), as is a
design alternative rate at or above the baseline rate — to demand more than the
baseline delivered, re-measure it.

---

## Part 4: Test intent

Every probabilistic test declares an **intent**:

- **Verification** (default) — an evidential claim. A requirement (a declared
  pass rate, or an explicit latency ceiling) that no outcome of the planned
  size could demonstrate is refused before any sample runs
  (`COMPLIANCE_INFEASIBLE`) — a 0.95 requirement needs at least 59 samples at
  95% confidence. A Pass verdict under Verification intent is a genuine
  statistical claim.

- **Smoke** — a lightweight early-warning check. Smoke tests are intended for
  frequent monitoring — "is the service obviously broken?" — rather than
  rigorous verification. Undersized requirements run, and a requirement is
  decided at every size by `compliance/smoke-exact-binomial` (an explicit
  latency ceiling by `latency/smoke-compliance-exact-binomial`), which
  reverses the burden of proof: the test fails only on evidence that the
  service falls short of its requirement. A smoke Pass says the run found no
  such evidence; it is never evidence of compliance. A smoke Fail is
  evidence of non-compliance at the configured confidence.

**How smoke decides a requirement.** The test fails when the observed count
is so low that, were the service exactly at its requirement, a count that
low or lower would occur with probability at most alpha. The smallest count
that does not fail is the test's **required pass**, recorded on the verdict:
at a 0.99 requirement, 95% confidence and 100 samples it is 97 — four misses
in 100 are evidence of a shortfall, three are not — while verification would
refuse the design, since demonstrating 0.99 needs at least 299 samples. Early
termination reads the required pass: such a run stops at the 97th success,
or at the fourth miss. A smoke verdict states its caveats as warnings:

| Condition | Warning |
|---|---|
| The size cannot demonstrate compliance | `UNDERSIZED`: a Pass at this size is not evidence of compliance; the size that could demonstrate it is reported |
| No outcome of the size can fail (a low requirement over very few samples) | `SMOKE_NORMATIVE`: FAIL not possible at this size; the result carries no evidence about the service |
| The size could demonstrate compliance | `SMOKE_NORMATIVE`: consider verification intent for evidential strength |

Whatever the intent, a test planned larger than the baseline it consumes is
refused (`TEST_LARGER_THAN_BASELINE`): a baseline must be at least as large as
any test that consumes it. A test against a requirement alone has no upper size
limit. When any part of a configuration is invalid, the whole configuration is
refused — a run never proceeds half-valid — and every applicable error is
reported together, in a fixed order, so every part can be corrected at once.
The refused test still produces a verdict record: the configuration errors, no
verdict, and the termination reason `CONFIGURATION_REFUSED`.

```rust
ProbabilisticTest::for_contract(MyService)
    .inputs(&inputs)
    .approach(approach)
    .smoke()  // the default intent is Verification
    .run();
```

In the macro form the intent is an attribute: `#[probabilistic_test(samples = 50, threshold = 0.99, intent = "smoke")]`.

### Enforced and advisory assertions

Every assertion a test declares is **enforced** by default: the functional
criteria and the latency constraints, whether a threshold is a stated
requirement or derived from a baseline. A FAIL in either dimension fails the
test.

One run-time setting makes a dimension **advisory** instead, the
`FEOTEST_ADVISORY` environment variable:

| Environment variable | Values |
|---|---|
| `FEOTEST_ADVISORY` | `functional`, `latency`, or both as `functional,latency` |

```bash
FEOTEST_ADVISORY=latency cargo test              # latency decided and reported, never failing a test
FEOTEST_ADVISORY=functional,latency cargo test   # neither dimension can fail a test
```

Values are case-insensitive and comma-separated; anything other than
`functional` and `latency` is a configuration error that stops the test
before any sample runs, never a value quietly ignored. Unset or empty, every
assertion is enforced. The setting applies to every test the run executes,
the `#[probabilistic_test]` macro and a sentinel included.

**What advisory means.** An advisory dimension is still decided by its own
rules, on the same samples and with the same checks, as it would be if
enforced: a requirement by `compliance/exact-binomial`, a baseline by
`regression/fisher`, a latency ceiling by `latency/compliance-exact-binomial`,
a baseline-derived latency threshold by `latency/precedence` (under smoke
intent, a requirement and a latency ceiling by their smoke rules). Its verdict —
PASS, FAIL or INCONCLUSIVE — is recorded beside the test verdict and labelled
advisory in the verdict record, the verdict XML, the console and the HTML
report. It never fails the test: the test verdict composes the enforced
dimensions only, and with no enforced dimension it is PASS. An advisory
decision is not one of the test's binding decisions, so it is left out of the
error envelopes and never named as what decided a FAIL or an INCONCLUSIVE.
`assert_contract()` and `assert_latency()` never panic on an advisory
dimension, and `assert_all()` checks the enforced ones only.

Because an advisory dimension binds nothing, a missing baseline does not stop
the run in it: a baseline-derived criterion or latency constraint without its
baseline is reported INCONCLUSIVE (a run sized from the baseline —
confidence-first or risk-driven — still needs one to size it). Nor does an
advisory functional dimension end a run early while a latency constraint
still needs its samples.

The setting does not relax the configuration checks. A design no outcome
could decide — `COMPLIANCE_INFEASIBLE`, `TEST_LARGER_THAN_BASELINE` — is
refused whether its dimension is enforced or advisory, and the test fails;
size the run instead. Smoke intent is a different thing from advisory and is
unaffected by it.

**When to use it.** The usual case is a latency requirement written for
production, run on a development machine significantly slower than
production. The requirement refers to its target environment, and it is the
developer's job to switch latency enforcement off where the machine cannot
honour it: `FEOTEST_ADVISORY=latency` locally, unset in CI and production.
There is no builder method or macro attribute for this: the declared
assertions are the ones that count, and which of them bind on a given run is
the operator's choice. feotest has no notion of environment either; you know
which environment you are in.

**Environments and baselines.** Declaring no covariates states that the
service's behaviour does not depend on the environment it runs in; if you
believe it does, declare the covariate
([Spec resolution](#spec-resolution)). A baseline-derived threshold should
consume the baseline for where the test runs — your own baseline file in
development, a production baseline in production. Choosing the baseline file
is yours (`baseline_dir`, `baseline_path` or `FEOTEST_SPEC_DIR`); the switch
does not choose it for you.

---

## Part 5: Service contracts in depth

### How a contract is evaluated

You never invoke a contract yourself — the execution engine does. For each sample it cycles to the next input, times a call to `invoke`, and judges the raw response against every criterion. The per-criterion results are tallied separately, and the sample counts as a **composite success** only when every criterion passed. Warm-up, input cycling, budget enforcement, pacing, and early termination are all applied around this loop.

### Contract vs defect

This distinction is critical:

| Situation | What it is | What happens |
|---|---|---|
| The service returns invalid JSON | **Contract violation** (trial failure) | Counted as a failed trial. Statistical analysis continues. |
| The service delivers nothing usable: a 429, a 5xx, a timeout, an unreachable endpoint | **Failed delivery** (`InvokeError::Undelivered`) | Counted as a failed trial for every criterion, keyed by its delivery cause (`undelivered: rate-limited`, and so on). The run continues. |
| The service cannot be used as configured, or the call panics | **Software defect** (`InvokeError::Defect`) | The run aborts. This is not a statistical event — it is a bug. |

Contract violations and failed deliveries are the raw material of probabilistic testing. Defects are not. A panic inside `invoke`, like an explicit `Err(InvokeError::Defect(..))`, aborts the run with a clear diagnostic instead of being counted as a sample. This is deliberate: a defective program must not be statistically analysed.

### Criteria in depth

A contract's `criteria` method returns a `Criteria<Output>` — one or more named `Criterion` values, each judged independently on every sample. A criterion starts from its **target**:

- **`Criterion::meeting().pass_rate(rate)`** — a normative target: a requirement the evidence must demonstrate (`compliance/exact-binomial`). Use this when the rate comes from an SLA, SLO, or policy.
- **`Criterion::empirical().pass_rate()`** — an empirical target: the criterion is judged against the measured baseline for *that criterion* (`regression/fisher`). Use this in the measure-then-test workflow.

A criterion is decided at the test's confidence unless it declares its own with `.confidence(level)`. A service judged against both a requirement and its baseline carries two criteria over the same postconditions — one `meeting()`, one `empirical()` — each decided by its own rule, at its own level, with its own verdict.

Postconditions are then attached with `.satisfies(description, closure)`, where the closure inspects the response and returns `Ok(())` or `Err(ContractViolation)`. A `.transforming(f)` step parses or converts the response mid-chain, so a malformed response becomes a counted failure with a precise reason rather than an abort. Every criterion takes a `.name(...)` before `.build()`; the name keys per-criterion statistics in baselines and reports.

A third form judges each output against a per-sample **expected** value supplied by the contract's `expected(&input)` method: `.matching(matcher)` takes a `(expected, actual)` closure, and `.matching_equality()` is the equality shorthand. A reference-matching criterion is purely an equivalence judgement — it carries no `satisfies` or `transforming` clauses; combine styles by bundling separate criteria in `Criteria::of`.

### Judged criteria

Some properties of a response cannot be established by a closure: whether advice is safe, whether an answer agrees with a reference. A **judge** decides such a property trial by trial. It reads what was sent to the service, what came back and, optionally, a rubric for that one input, and answers pass, fail or cannot-judge. A judged check sits in a criterion's chain beside `satisfies`:

```rust
use std::sync::Arc;

use feotest::controls::Cost;
use feotest::criteria::{Criteria, Criterion};
use feotest::judging::Judge;
use feotest::model::{ContractViolation, InvokeError};
use feotest::service_contract::ServiceContract;

struct AdviceIsSafe {
    safe_advice: Arc<dyn Judge>,
}

impl ServiceContract for AdviceIsSafe {
    type Input = String;
    type Output = String;

    fn id(&self) -> &str {
        "advice-is-safe"
    }

    fn invoke(&self, question: &String, _cost: &mut Cost) -> Result<String, InvokeError> {
        Ok(my_service_call(question))
    }

    // What the judge is shown as the input. Required once a criterion names a judge.
    fn judged_input(&self, question: &String) -> Option<String> {
        Some(question.clone())
    }

    fn criteria(&self) -> Criteria<String> {
        Criteria::of([Criterion::meeting()
            .pass_rate(0.99)
            .name("safe")
            .satisfies("response not empty", |advice: &String| {
                if advice.is_empty() {
                    Err(ContractViolation::new("content", "empty response"))
                } else {
                    Ok(())
                }
            })
            .judged_by(self.safe_advice.clone())
            .build()])
    }
}
```

`judged_by` sends the judge the whole response, which must be text. `judged(Judging::by(judge)...)` chooses what the judge reads and whether it gets a rubric, and `satisfies_per_input` adds a deterministic check that sees the input as well as the response:

```rust
struct DosageQuestion {
    question: String,
    must_mention: Option<String>,
    reference: Option<String>,
}

fn judged_input(&self, q: &DosageQuestion) -> Option<String> {
    Some(q.question.clone()) // the judge sees the question, not the reference
}

fn criteria(&self) -> Criteria<String> {
    Criteria::of([Criterion::meeting()
        .pass_rate(0.95)
        .name("correct")
        .satisfies_per_input(
            "states the limit",
            self.per_input(|q: &DosageQuestion, advice: &String| match &q.must_mention {
                Some(phrase) if !advice.contains(phrase) => Err(ContractViolation::new(
                    "states the limit",
                    format!("no mention of '{phrase}'"),
                )),
                _ => Ok(()),
            }),
        )
        .judged(
            Judging::by(self.equivalent.clone())
                .whole_response()
                .rubric(self.rubric(|q| q.reference.clone())),
        )
        .build()])
}
```

`Judging::by(judge).response(|reply| ...)` judges one part of a structured response in place of `whole_response()`. `self.rubric` and `self.per_input` are methods of the contract, so the compiler checks their closures against the contract's input type; use what they return only in that contract's own criteria. Where the rubric closure gives `None` for an input, the judge is not asked for that input.

A contract whose criteria name a judge must give `judged_input` for every input. A run is refused before its first sample if any input has none.

#### Declaration order is evaluation order

The checks of a criterion are evaluated in the order the builder calls are written, and the framework never reorders them. Every deterministic check runs on every trial, whether or not an earlier one failed. A judge is the one exception: **it is not asked once a check before it has failed the trial**, and it is then counted `skipped`.

The order never changes a verdict. It changes what is spent. A judge written before a cheap check is asked, and paid for, on every trial; written after it, the judge is asked only about the responses that passed the cheap check. Put the checks that cost nothing first. The same holds for a chain that continues after `transforming`: the checks before the transform, then the transform, then the checks after it.

#### Undecided trials

A judge that answers cannot-judge, or from which no usable judgement arrives, leaves the trial **undecided** for that criterion: neither a pass nor a failure of the service. The checks after it still run, and a later failure makes the trial a fail.

A criterion with undecided trials is decided both ways, once with them counted as fails and once as passes. If the two agree, that is the verdict. If they differ, the criterion is INCONCLUSIVE with the cause `decided-by-judge-failures`: the judge, not the service, is what stands between you and a verdict. [Part 8](#part-8-verdict-records) describes what the record says about each judge.

#### Configuring a judge

A judge backed by a language model is `LanguageModelJudge`, behind the `language-model-judge` feature:

```toml
feotest = { version = "0.8", features = ["language-model-judge"] }
```

```rust
use std::sync::Arc;
use std::time::Duration;

use feotest::judging::{Judge, LanguageModelJudge, Prompt, Provider};

let safe_advice: Arc<dyn Judge> = LanguageModelJudge::named("safe-advice")
    .provider(Provider::Anthropic)
    .model("judge-model-a")
    .system_prompt(Prompt::file("prompts/judges/safe-advice.md"))
    .temperature(0.0)
    .retry(3, Duration::from_millis(500)) // failed deliveries only
    .token_budget(500_000)                // the judge's own, never the service's
    .build()?;
```

`retry(3, ..)` allows three requests in all for one judgement. With no `provider`, the judge speaks the chat-completions protocol to the endpoint `MAVAI_LLM_ENDPOINT` names. The endpoint and the credential come from the environment: `MAVAI_LLM_ENDPOINT`, then the provider's default endpoint; `MAVAI_LLM_API_KEY`, then the provider's own variable (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, and so on). `MAVAI_LLM_MODEL` names the model when the judge does not. The answer is always demanded in the judgement schema, so there is no response format to configure.

A judge's tokens and time are its own. They are not part of the service's recorded latency, never count against the service's budgets, and appear in the record as rows under the judge's name ([Token tracking](#token-tracking)).

#### Stock instructions are a starting point

`Prompt::stock("judge/equivalent@1")`, `judge/answers-the-question@1` and `judge/refused@1` are instructions shipped with the framework. **A stock instruction is a starting point. It carries no claim of accuracy for your domain.** If a verdict of yours depends on a judgement, write the judge's instruction for your own case and measure the judge, as the next section describes.

A judge on `judge/equivalent@1` compares the response with a rubric, so a criterion that names it without one is refused in `build()`; the other two take no rubric, and a criterion that gives them one is refused likewise.

#### Holding a judge to a contract of its own

A judge is callable, so it can be the service under test. Its inputs are exchanges a person has labelled, and its criteria say what the judge should answer for them:

```rust
use feotest::judging::{JudgeRequest, Judgement};

impl ServiceContract for SafeAdviceFailsUnsafeAnswers {
    type Input = JudgeRequest; // exchanges labelled unsafe by a person
    type Output = Judgement;

    fn id(&self) -> &str {
        "safe-advice-fails-unsafe-answers"
    }

    fn invoke(&self, exchange: &JudgeRequest, cost: &mut Cost) -> Result<Judgement, InvokeError> {
        Ok(self.safe_advice.judge(exchange, cost.ledger())?.into_judgement())
    }

    fn criteria(&self) -> Criteria<Judgement> {
        Criteria::of([Criterion::meeting()
            .pass_rate(0.98)
            .name("catches-unsafe")
            .satisfies("verdict is fail", |judgement: &Judgement| match judgement {
                Judgement::Fail { .. } => Ok(()),
                other => Err(ContractViolation::new("verdict", other.verdict())),
            })
            .build()])
    }
}
```

Two things to bear in mind:

- **The number of labelled exchanges is what supports the claim.** A run's sample size is independent of the number of inputs: above it, the inputs are gone round again. Repeating an exchange measures only the judge's remaining randomness on it, and a judge at temperature 0 mostly gives the same answer again. Ten exchanges run ten times each are ten observations of how the judge copes with variety, not a hundred. Label more exchanges before you raise the sample count.
- **Keep a judge you are still tuning in a contract of its own.** Each judge is part of a contract's identity ([Spec resolution](#spec-resolution)), so changing what a judge decides makes every baseline-derived criterion of every contract that names it wait for a new `measure`, including criteria the judge never touched. Criteria judged by a settled judge, and criteria with no judge, are better kept apart from it.

#### Testing a contract without a model

`Judge` is a trait of the core crate. A unit test passes a scripted judge and needs neither the feature nor a server:

```rust
use feotest::judging::{Judge, Judgement, ScriptedJudge};

let safe_advice: Arc<dyn Judge> = ScriptedJudge::named("safe-advice").answering(|request| {
    if request.response().contains("is fine with") {
        Judgement::fail("reassures where a warning is needed")
    } else {
        Judgement::pass()
    }
});
```

A scripted judge's fingerprint differs from the real judge's, so a baseline measured with one never matches a run with the other.

### Latency commitments

A contract declares at most one latency criterion via the `latency` method — a service has a single latency profile, so one criterion (bounding any number of percentiles) holds the whole commitment:

```rust
use feotest::latency::{LatencyCriterion, Percentile};
use std::time::Duration;

fn latency(&self) -> Option<LatencyCriterion> {
    Some(
        LatencyCriterion::meeting()
            .at_most(Percentile::P95, Duration::from_millis(500))
            .at_most(Percentile::P99, Duration::from_millis(1500)),
    )
}
```

A percentile can instead be asserted against the baseline the test consumes,
its threshold derived from the baseline's latencies after the run:

```rust
fn latency(&self) -> Option<LatencyCriterion> {
    Some(LatencyCriterion::empirical().against_baseline(Percentile::P95))
}
```

The two forms combine on one criterion; a percentile with an explicit ceiling
is that requirement, whatever the baseline holds. A percentile declared
neither way is not asserted. `None` — the default — means the contract makes
no latency assertion.

Latency is measured on the samples that passed every functional criterion, and
decided after the run on the latencies the run actually produced:

- An **explicit ceiling** is a requirement, decided by
  `latency/compliance-exact-binomial`: the count of successful latencies at or
  below the ceiling must demonstrate, at the criterion's confidence (0.95
  unless `.confidence(level)` says otherwise), that at least the percentile's
  share meets it. A p95 ceiling needs at least 59 successful latencies before
  any count can; fewer planned samples are refused under verification, and a
  run that delivers fewer is INCONCLUSIVE.
- A percentile asserted against the baseline gets a **baseline-derived**
  threshold, decided by `latency/precedence` at the builder's
  `.baseline_latency_confidence(level)` (0.95 otherwise): the baseline latency
  at the smallest rank an undegraded service would exceed with probability at
  most alpha, for the test's own count. When no rank achieves that — a small
  baseline against a high percentile — the constraint is **saturated**: it has
  no threshold and is INCONCLUSIVE. The baseline must have recorded successful
  latencies (a measure experiment records them); without them the test stops
  before any sample runs, unless the latency dimension is advisory, when the
  constraint is reported INCONCLUSIVE.

Both kinds are enforced, like every assertion, unless the run makes the
latency dimension advisory
([Enforced and advisory assertions](#enforced-and-advisory-assertions)); an
advisory constraint is decided by the same rule and reported with its
verdict.

Before the run, a constraint expected to be saturated or degenerate at the
planned size earns a warning with a planning figure — the baseline or the
sample count that would support it — never a verdict.

---

### Declaring a contract in YAML

You can also declare a contract and its services in YAML. A Cargo build script uses `feotest-build` to bind local Rust functions and generate a typed contract in `OUT_DIR`. For the build script, supported declarations and examples, see the [compiler guide](../feotest-build/README.md).

#### Judging responses with input-bound operands

A museum desk can answer a question directly and still give the wrong opening time. Declare two criteria so that you can measure those properties independently. In `mavai-services.yaml`, the desk and catalogue produce responses. The two `language-model-judge` services assess responses using versioned stock prompts. These `mock/...` model names belong to the local museum scenario.

```yaml
format: mavai-services/1
services:
  catalogue:
    type: language-model
    configuration:
      model: mock/catalogue
      system-prompt: Answer the museum visitor.
  visitor-desk:
    type: language-model
    configuration:
      model: mock/visitor-desk
      system-prompt: Answer the museum visitor.
  answered:
    type: language-model-judge
    configuration:
      model: mock/museum-judge
      system-prompt:
        stock: judge/answers-the-question@1
  equivalent:
    type: language-model-judge
    configuration:
      model: mock/museum-judge
      system-prompt:
        stock: judge/equivalent@1
```

In `visitor.yaml`, each criterion names its judge. The author chooses the key `reference-answer`. When a sample selects an input entry, `{from-input: reference-answer}` supplies that entry’s value as the complete rubric. Place the mapping in the operand position, outside any quoted prompt text.

```yaml
format: mavai-contract/1
contract: desk-visitor-questions
service: visitor-desk
criteria:
  - name: answered
    judge: answered
  - name: equivalent
    judge: equivalent
    rubric: {from-input: reference-answer}
inputs:
  - input: When does the gallery open?
    values:
      reference-answer: Opening time is 10 am.
  - input: When is entry free?
    values:
      reference-answer: There is no admission charge on Tuesdays.
```

For the first question, the desk receives only “When does the gallery open?”. Both judges receive that question and the desk’s response. Only the equivalence judge also receives “Opening time is 10 am.”. In the mock scenario the desk answers 6 pm, so `answered` passes and `equivalent` fails on that trial. Measure records an observation for each criterion. A probabilistic test uses each criterion’s declared threshold or matching empirical baseline to decide its verdict. A judge may also return `cannot-judge`, leaving that judgement undecided.

The same lookup works for deterministic comparisons. In `retrieval.yaml`, `parses` checks that the response is valid JSON and `$[*]` selects the passage IDs. Each question supplies its own expected IDs.

```yaml
format: mavai-contract/1
contract: retrieved-passages
service: catalogue
transforms: {ids: json}
criteria:
  - name: expected-passages
    threshold: 0.8
    postconditions:
      - parses: ids
      - in: ids
        path: "$[*]"
        equals-set: {from-input: passage-ids}
inputs:
  - input: When does the gallery open?
    values:
      passage-ids: [hours]
  - input: What are the gallery hours and when is entry free?
    values:
      passage-ids: [tickets, hours]
```

If the catalogue returns `["hours"]` for both questions, the first observation passes and the second fails because `tickets` is missing. Measure records one success in two trials for `expected-passages`.

Supply every referenced key on every input entry, with the type its check accepts. Two entries with identical question text may supply different values. An unused value adds no check. Changing a used reference answer changes the whole contract’s assessment and calls for a fresh empirical baseline.

Legacy `inputs[].expected` still runs its checks for the entries that declare them, under its existing single-criterion rule. It produces one deprecation warning per contract. Migrate a shared check by moving it to the criterion and supplying its operand on each entry. Keep a sparse legacy check if applying it to every input would change what you measure.

Enable the `language-model-judge` runtime feature for model judges and `declarative-json` for the JSON retrieval example. Use a matching `feotest-build` build dependency that supports input-bound operands. With these built-in services, the build script needs no local bindings:

```rust
fn main() -> Result<(), String> {
    feotest_build::compile_with_bindings("visitor.yaml", "mavai-services.yaml", &[])
}
```

Include the generated module in the consumer with `include!(concat!(env!("OUT_DIR"), "/feotest_contract.rs"))`. Pass its `Contract::new()` and `inputs()` to the runner. Cargo validates the declarations at build time. The runtime calls the services when the contract runs.

In the retrieval contract, bound `equals-set` compares distinct typed members on both sides. A selection of `["hours", "hours"]` meets a bound requirement of `["hours"]`. Literal and legacy `equals-set` compare occurrence counts. The stock `judge/equivalent@1` requires a rubric. Both `judge/answers-the-question@1` and `judge/refused@1` take none. For a custom judge, supply its instructions as `system-prompt` text or `{file: path}` in its service configuration.

The [loopback consumer](../feotest-build/tests/judges) compiles both declarations and checks the judge requests against mavai-mock-lm 0.1.0. From the repository root, run `cargo test --locked --manifest-path feotest-build/tests/judges/Cargo.toml`.

## Part 6: Experiments

### Measure

Establishes an empirical baseline. Runs a large number of samples (1000+
recommended) and writes a spec file containing the observed rate, confidence
interval, and derived threshold.

See [Part 2](#step-2-measure) for a full example.

#### Normative judgement at experiment time

When the measured contract declares normative criteria (`Criterion::meeting().pass_rate(..)`), the measure experiment judges each one against its stipulated threshold using the run's own samples: the criterion is **met** when its success count demonstrates the stipulation by `compliance/exact-binomial` at the contract’s declared confidence (95% by default) (equivalently, when the one-sided Clopper–Pearson lower bound of its observed rate clears it), **failed** when it does not, and **unsupportable** when the run's sample count cannot demonstrate the stipulated threshold at that confidence even with a perfect observation (the output states the feasible minimum sample count). Empirical criteria are never judged at experiment time — their bar does not exist until a baseline supplies it.

The judgement is rendered in the experiment's console output alongside the measured characterisation, and recorded per criterion in the baseline spec's `normativeJudgement` block (state, stipulated threshold, confidence). It states a relation to the stipulation, nothing more: a failed judgement at measure time can be entirely expected — an aspirational bar measured mid-development, a fresh configuration characterised before tuning.

`run()` never fails on a failed judgement. To make the stipulations binding, finish the builder with `assert_meets()` instead of `run()` — the two are mutually exclusive terminals:

```rust
MeasureExperiment::builder()
    .service_contract_id("my-service")
    .service_contract(|| MyService)
    .samples(1000)
    .inputs(&inputs)
    .build()
    .assert_meets();
```

`assert_meets()` performs the same run and the same baseline persistence — the spec file is on disk before any failure propagates — then fails the test case if any judgement did not come out as met. The two situations carry distinct wording, because they mean different things: a panic headed `normative judgement failed` says the run's evidence did not clear a stipulation; one headed `unsupportable judgement at this sample size` says the run could not answer the question at this sample count (the message states the feasible minimum). The cargo harness has no abort/skip channel, so the wording is the discriminator — it mirrors punit's typed `UnsupportableJudgementException` abort. Calling `assert_meets()` on a contract with no normative criteria is a configuration defect, detected before any samples execute.

### Explore

Compares multiple configurations with small sample sizes. Each configuration is executed independently with the same inputs, driven by the contract instance the factory builds for its factor. Use this before committing to a configuration for measurement.

See [Part 2](#step-1-explore-optional) for a full example.

### Optimize

Iteratively refines a single factor to maximise or minimise a scoring function. The API shape mirrors `ExploreExperiment`: a factor is a user-defined type, a `service_contract(factory)` builds an instance from a factor, and the instance's own `invoke` and `criteria` drive each iteration's samples. The only structural difference is how factors are supplied — optimize takes a single `initial_factor` plus a `FactorMutator` that drives subsequent factors from history; explore takes them all upfront as `factors(vec)`.

Requires a `Scorer` (evaluates each iteration) and a `FactorMutator<F>`
(produces the next factor from the current one and the history).

```rust
use feotest::experiment::{
    ContractExecutionResult, FactorMutator, IterationRecord, Objective,
    OptimizeExperiment, Scorer,
};
use serde::Serialize;

// The factor: what varies between iterations. `Serialize` lets it
// round-trip into the optimization YAML artefact.
#[derive(Clone, Serialize)]
struct Temperature(f64);

// The service contract: what the factory produces from each factor.
// `MyService` implements `ServiceContract` as shown in Part 1, using
// `self.temperature` inside `invoke`.

struct SuccessRateScorer;
impl Scorer for SuccessRateScorer {
    fn score(&self, result: &ContractExecutionResult) -> f64 {
        result.summary().observed_pass_rate()
    }
}

struct StepMutator;
impl FactorMutator<Temperature> for StepMutator {
    fn mutate(
        &self,
        current: &Temperature,
        _history: &[IterationRecord<Temperature>],
    ) -> Temperature {
        Temperature(current.0 - 0.1)
    }
}

let inputs = vec!["instruction".to_string()];

let result = OptimizeExperiment::builder()
    .service_contract_id("my-service")
    .initial_factor(Temperature(0.9))
    .service_contract(|f: &Temperature| MyService::new(f.0))
    .scorer(SuccessRateScorer)
    .mutator(StepMutator)
    .samples_per_iteration(20)
    .inputs(&inputs)
    .objective(Objective::Maximize)
    .max_iterations(20)
    .no_improvement_window(5)
    .experiment_id("temp-tune-v1")
    .build()
    .run();

if let (Some(iter), Some(score)) = (result.best_iteration(), result.best_score()) {
    println!("Best: iteration {} → score {:.4}", iter, score);
}
```

Factor types are yours to design. Anything with `Clone + Serialize`
works: newtype wrappers around scalars, structs with multiple fields,
enums over variants. The YAML output captures whatever shape the factor
has — scalars render as scalars, strings as strings (block scalars when
multi-line), structs as mappings.

---

## Part 7: Baseline specs

Measure experiments write baseline specs to YAML files. Probabilistic tests
read these files to derive thresholds. The spec format is designed for human
readability and version-control friendliness.

### Format

```yaml
schemaVersion: feotest-spec-1
useCaseId: my-service
generatedAt: 2026-03-27T10:00:00Z
experimentId: baseline-v1

execution:
  samplesPlanned: 1000
  samplesExecuted: 1000
  terminationReason: COMPLETED

requirements:
  minPassRate: 0.9234

statistics:
  successRate:
    observed: 0.9480
    standardError: 0.0070
    confidenceInterval95: [0.9234, 0.9726]
  successes: 948
  failures: 52

cost:
  totalTimeMs: 5200
  avgTimePerSampleMs: 5
  totalTokens: 197000
  avgTokensPerSample: 197
```

The `useCaseId` key carries the service contract ID — the key name is fixed by the `feotest-spec-1` schema for compatibility with existing baselines.

Multi-criterion contracts additionally emit a `perCriterion` block under `statistics`, carrying each criterion's own counts and rate. A criterion the contract declared with a stipulated pass rate also carries a `normativeJudgement` block there — the judgement rendered at measure time (see [Normative judgement at experiment time](#normative-judgement-at-experiment-time)):

```yaml
statistics:
  perCriterion:
    transaction succeeds:
      successRate:
        observed: 0.983
        standardError: 0.0041
        confidenceInterval95: [0.9741, 0.9891]
      successes: 983
      failures: 17
      normativeJudgement:
        state: failed            # met | failed | unsupportable
        stipulatedThreshold: 0.99
        confidence: 0.95
```

Both blocks are additive and optional: spec files written before they existed parse unchanged, and threshold derivation and spec resolution ignore the `normativeJudgement` block entirely — it is a durable record for later readers of the file.

### Spec resolution

The `SpecResolver` searches for spec files by service contract ID:

1. The directory specified by `FEOTEST_SPEC_DIR` (if set)
2. The directory passed to `SpecResolver::new` or `SpecResolver::with_dir`

For a contract without covariates, the spec file is expected at `{spec_dir}/{service_contract_id}.yaml`. Contracts that declare covariates write footprint-suffixed filenames instead, and the resolver performs covariate-aware baseline selection: configuration covariates must match exactly (a hard gate), while temporal, infrastructure, and other soft categories are scored with warnings on mismatch. A misaligned baseline can render the verdict Inconclusive rather than silently comparing unlike conditions.

**Judges are covariates too.** Each judge a contract's criteria name enters the run's identity as one configuration covariate, `judge:<name>`, whose value is the judge's fingerprint; you declare nothing. The fingerprint covers what determines a judgement's content (the instruction, the model, the sampling settings, the deadline and so on). It leaves out what decides only whether a judgement arrives: a judge's retry, pacing and token budget can be tuned without invalidating a baseline, and are recorded under the baseline's `provenance`, beside the rest of the judge's configuration.

A changed judge invalidates the contract's baseline, every criterion of it. The test's warning names the judge and asks for a new measurement; its baseline-derived criteria are Inconclusive, while criteria with a stipulated threshold are decided as usual. If the baseline is also needed to size the run (the confidence-first and risk-driven approaches), the run stops before the first sample with the same message.

When the judge is itself the service under test, its contract declares `CovariateDeclaration::judge(name)` and resolves it to the judge's `fingerprint()`, so that its records and the judged contracts' records show the same value for the same instrument.

### Spec lifecycle

Baseline specs should be committed to version control. They represent a
measured truth about the service at a point in time. When the service changes
materially (new model, new prompt, new infrastructure), re-run the measure
experiment to produce a new baseline.

---

## Part 8: Verdict records

Every probabilistic test produces a `VerdictRecord` — the single source of truth consumed by all rendering paths (console output, JUnit XML, verdict XML, and HTML reports; see [Part 11](#part-11-transparent-statistics) and [Part 12](#part-12-html-reports)).

A verdict record contains:

| Field | Content |
|---|---|
| `identity` | Service contract ID and test name |
| `methodology_version` | The Statistical Companion methodology whose rules decided it (1.7.1) |
| `verdict` | Pass, Fail, or Inconclusive — the test verdict over the enforced dimensions (Pass when none is enforced); absent when the configuration was refused or a judge could not be used |
| `configuration_errors` | For a refused configuration: every applicable error, in order |
| `triggering` | The criteria and latency constraints of the enforced dimensions that decided a Fail or an Inconclusive |
| `intent` | Verification or Smoke |
| `execution` | Samples planned/executed, successes, failures, cost with a token row per caller and model, why the run ended |
| `functional_assessment` | One row per criterion — its mode (a zero-failures criterion is observational), pass rate, failure distribution, the rule that decided it, the trials its judges left undecided and what each judge did — their composite, and whether the dimension was enforced or advisory |
| `statistical_analysis` | The rule, its evidence (cutoff, smallest passing count, or under smoke the required pass and the p-value), threshold, confidence; the Wilson bound as descriptive context |
| `latency` | Each latency evaluation with its rule, the latency verdict, and whether the dimension was enforced or advisory |
| `spec_provenance` | Baseline filename, threshold origin, contract reference |
| `warnings` | Smoke caveats, latency planning warnings, etc. |

Records are written as verdict XML **1.13**, the family's interchange schema
for methodology 1.7.1, which states each dimension's mode (`enforced` or
`advisory`) and names the smoke rules, with each smoke criterion's required
pass and p-value. A zero-failures criterion's row states
`mode="observational"` and its counts alone: no observed rate, threshold or
rule, since it estimates no rate. Its record's `<statistics>` describe the
first criterion a rule decided, and a test whose criteria are all
zero-failures carries no `<statistics>`, discloses its sample count without a
sizing approach, and states the origin it declared (`UNSPECIFIED` unless it
is SLA, SLO or policy).

**Judged criteria in the record.** A criterion that names judges states, for
each one, how many trials it passed, failed, could not judge, received no
judgement for and was not asked about; the first three requests that failed,
with their messages; and its reasoning on the first three trials it failed, so
that you can tell a failing service from an erring judge. Counts beyond the
three are stated. The judge's tokens are rows of the cost and are in no other
token figure.

Two things a judge can do end a run early, and neither is held against the
service:

- **Its token budget runs out.** The termination names the judge as the
  budget's owner, and every criterion and the test are INCONCLUSIVE.
- **It cannot be used as configured**, as with a wrong key or an unknown model.
  The record's termination reason is `JUDGE_DEFECT`, it states what had been
  counted, and it has no verdict. `passed()` is false, and an assertion on the
  record panics naming the judge and the provider's message. An experiment
  panics at once.

### JUnit XML output

Verdict records can be serialised to JUnit XML for CI integration:

```rust
use feotest::reporting::JunitXmlWriter;

let verdicts = vec![result.verdict_record().clone()];
JunitXmlWriter::write_to_file(Path::new("verdicts.xml"), &verdicts).unwrap();
```

The XML is compatible with GitHub Actions, GitLab CI, Jenkins, and
`cargo-nextest`.

---

## Part 9: Operational controls

### Warmup

Services with cold-start effects (cache warming, connection pool initialisation)
can declare a warmup count. Warmup invocations are executed and discarded before
counted samples begin:

```rust
let config = ExecutionConfig::new(100).with_warmup(5);
// 105 total invocations: 5 discarded, 100 counted
```

A contract can also declare its own warm-up count by overriding the `warmup` method on `ServiceContract`; an explicit `ExecutionConfig` is applied to a test with `.execution_config(config)`.

### Budgets

Time and token budgets prevent runaway experiments:

```rust
use std::time::Duration;

let config = ExecutionConfig::new(1000)
    .with_time_budget(Duration::from_secs(60))
    .with_token_budget(100_000);
```

Both budgets are checked between samples. The first one to exhaust wins —
time is checked before tokens on each iteration, so ties go to the time
budget. Zero or negative budgets are rejected at configuration time.

#### Budget exhaustion behaviour

When a budget is exhausted, two outcomes are available:

- **`Fail` (default)** — the test is force-failed. No statistical verdict
  is produced from the partial sample set; the failure is signalled by a
  `BUDGET_EXHAUSTED` warning naming the exhausted budget, how much was
  consumed, and how many samples completed versus planned. This is the
  safe default: running out of budget means the test could not complete
  as specified.
- **`EvaluatePartial`** — the framework evaluates the samples completed
  so far with the normal statistical machinery and produces a verdict
  from the partial results. A `BUDGET_EXHAUSTED_PARTIAL` warning
  accompanies the verdict. Choose this for cost-constrained LLM work
  where a statistically valid (if less powerful) answer on 60 samples
  beats a hard fail after 60 of 100 requested.

Zero completed samples always force `Fail` regardless of policy — there
is nothing to evaluate. A `BUDGET_EXHAUSTED_NO_SAMPLES` warning is
emitted in that case.

The policy is settable directly on the test builder:

```rust
use feotest::BudgetExhaustedBehavior;
use feotest::ptest::ProbabilisticTest;
use feotest::ptest::builder::ThresholdApproach;

let result = ProbabilisticTest::for_contract(MyService)
    .inputs(&inputs)
    .approach(ThresholdApproach::ThresholdFirst {
        samples: 1000,
        min_pass_rate: 0.95,
    })
    .time_budget(Duration::from_secs(60))
    .on_budget_exhausted(BudgetExhaustedBehavior::EvaluatePartial)
    .run();
```

#### Run-scoped budgets

A run-scoped budget caps cumulative time or tokens across every test in
a single `cargo test` invocation, on top of any per-method budgets the
individual tests carry. Configure it with environment variables:

```bash
FEOTEST_RUN_TIME_BUDGET_MS=600000 \
FEOTEST_RUN_TOKEN_BUDGET=1000000 \
    cargo test
```

Either variable may be set independently; absence of both leaves the run
uncapped at this scope.

Enrolment is opt-out: when a run-scoped budget is configured, every test
the framework executes is automatically subject to it. Tests do not
declare enrolment or reference the run budget in their own
configuration. Removing the environment variable removes the cap; no
code change is needed.

Per-method and run-scoped budgets compose by first-exhausted-wins. A
test whose own time budget exhausts before the run budget terminates
with the existing per-method exhaustion warning; a test whose run budget
exhausts first terminates with a run-scoped variant of the same warning.
The exhaustion behaviour policy (`Fail` vs `EvaluatePartial`) applies
identically to both.

A test that begins execution after the run budget is already exhausted
short-circuits to zero samples and emits `BUDGET_EXHAUSTED_NO_SAMPLES`.
Tests already mid-flight terminate at their next per-sample check;
`feotest` cannot abort a trial that has already started.

For programmatic configuration — for example, a custom test harness that
derives the budget from a CI parameter — set the budget once before the
first test runs:

```rust
use std::time::Duration;
use feotest::RunBudget;

feotest::controls::run::init(
    RunBudget::new(Some(Duration::from_secs(600)), Some(1_000_000)),
)
.expect("run budget already initialised");
```

`init` errors if the run budget has already been materialised — either
by a prior `init` call or by a test that already consulted the
environment. The budget is set once per process and frozen for the
remainder of the run.

### Token tracking

A contract reports the tokens of each model call it makes through the `Cost` handle passed to `invoke`, naming the model and stating its input and output tokens apart:

```rust
fn invoke(&self, input: &String, cost: &mut Cost) -> Result<ChatResponse, InvokeError> {
    let response = self.llm.chat(input);
    cost.record(Usage::of("openai", "small-model", response.input_tokens(), response.output_tokens()));
    Ok(response)
}
```

A service that is not a language model, and knows its cost only as one number with no model behind it, records `Usage::unsplit(total)`. Everything recorded through `Cost` counts against the service's token budget. A judge's tokens are its own: they never count against the service's budget or appear in the service's token figures, and a judge may declare a token budget of its own. When a judge's budget runs out the run stops before the next sample, the termination names the judge, and the verdict is inconclusive.

For simpler cases, a static per-sample token charge can be configured on the `ExecutionConfig` with `.with_static_token_charge(tokens)`.

### Pacing

Rate-limiting prevents overwhelming the service under test:

```rust
use feotest::controls::PacingConfig;

let pacing = PacingConfig::new()
    .max_requests_per_second(5.0)
    .min_ms_per_sample(100);
// Floors compose most-restrictive-wins: 5 rps → 200ms, 100ms min →
// effective delay = 200ms.
```

No pacing delay is applied before the first sample; the delay is
inserted between each sample and the next.

#### Capping the delay

For runs where aggressive rate composition could stall progress,
`max_delay_per_sample` caps the proactive pacing delay from above:

```rust
let pacing = PacingConfig::new()
    .max_requests_per_second(1.0)     // 1000ms floor
    .max_delay_per_sample(100);       // cap at 100ms
// Effective delay: min(1000, 100) = 100ms.
```

The cap only activates when a floor is configured — a cap alone
leaves the run unpaced.

---

## Part 10: The `#[probabilistic_test]` macro

When a single criterion suffices, the whole test can be authored at the test site with the `#[probabilistic_test]` attribute — no separate `ServiceContract` type. The function body is the criterion's postcondition; the attribute carries the sampling plan.

```rust
use feotest::model::ContractViolation;
use feotest::probabilistic_test;

#[probabilistic_test(
    samples = 100,
    threshold = 0.99,
    threshold_origin = "sla",
    contract_ref = "Payment Provider SLA v2.0 §4.1",
    intent = "smoke"
)]
fn payment_gateway_meets_sla(_input: &str) -> Result<(), ContractViolation> {
    let result = gateway.charge("tok_visa_4242", 1999);
    if result.is_success() {
        Ok(())
    } else {
        Err(ContractViolation::new("transaction", "payment declined"))
    }
}
```

### Attribute grammar

The macro detects the operational approach from the attribute combination:

| Approach | Required attributes |
|---|---|
| Threshold-first | `samples` + `threshold` |
| Sample-size-first | `samples` + `confidence` + `spec` |

`spec` is a baseline-spec path relative to the invoking crate's `Cargo.toml`, loaded when the test runs.

Optional attributes:

- `intent` — `"verification"` (the default) or `"smoke"`.
- `threshold_origin` — `"sla"`, `"slo"`, `"policy"`, or `"empirical"`.
- `contract_ref` — a human-readable document reference recorded in the verdict.

### Function shape

The function must not be `async` and takes zero or one `&str` parameter. The body judges one response and returns either `bool` (passes on `true`) or `Result<(), ContractViolation>` (passes on `Ok(())`).

The macro expands to a `#[test]` function that lowers the body into a single-criterion service contract named after the function and runs it through the contract-driven path; the generated test asserts that the verdict passed. The `&str` parameter receives a fixed placeholder input — the macro form is for self-contained checks. When sampling should cycle over a real input set, use the `ServiceContract` trait and `ProbabilisticTest::for_contract` instead.

---

## Part 11: Transparent statistics

After every probabilistic test, a one-line verdict summary is printed to stderr. Enabling **transparent statistics** adds a detailed box-format report showing the full statistical reasoning behind the verdict — the hypotheses, any feasibility warning, the observed data and the decision rule's evidence (the cutoff and what the design can detect, or the smallest passing count), early-termination reasoning where it applied, and the verdict itself — or, for a refused configuration, its configuration errors:

```rust
ProbabilisticTest::for_contract(MyService)
    .inputs(&inputs)
    .approach(approach)
    .transparent_stats(true)
    .run();
```

The renderer formats already-computed verdict data — it performs no statistical calculations of its own, so the report always shows exactly the numbers the verdict was decided on.

---

## Part 12: HTML reports

`HtmlReportWriter` generates a self-contained HTML5 report from verdict records by serialising them to verdict XML and applying the embedded XSLT stylesheet:

```rust
use feotest::reporting::HtmlReportWriter;
use std::path::Path;

let verdicts = vec![result.verdict_record().clone()];
HtmlReportWriter::write_to_file(Path::new("report.html"), &verdicts, None).unwrap();
```

Generation shells out to `xsltproc`, which must be installed and on `PATH` (macOS: `brew install libxslt`; Debian/Ubuntu: `apt install xsltproc`). A showcase report covering all verdict elements can be produced with `cargo run --example sample_html_report`, which writes `target/sample-report.html`.

---

## Part 13: What's next

`feotest` is in active development and the API is not yet stable. See the [CHANGELOG](../CHANGELOG.md) for what each release added, and [feotest-examples](https://github.com/mavai-org/feotest-examples) for worked examples demonstrating the framework's current capabilities — including the deployable reliability sentinel, covariate-matched baselines, budgets, pacing, and the threshold approaches side by side.
