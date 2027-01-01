# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.11.0] — 2027-01-01

Declare a System One model as a criterion judge. Each selected verdict or undecided cause contributes one observation, with bounded evidence in all four run modes. Compile these declarations with feotest-build 0.4.0 and enable the decision-model runtime feature.

## [0.10.0] - 2026-12-31

Compile decision-model YAML using feotest-build 0.3.0 and enable the decision-model runtime feature to measure System One outcomes.

## [0.9.0] - 2026-12-29

Declare per-input operands in `values` and reference them from criterion comparisons and judge rubrics with `from-input`. Existing `inputs[].expected` declarations keep their scoring and emit one deprecation warning per file. Baseline matching includes the complete assessment when a contract consumes a bound value. Measure, test, explore and optimize retain bounded evidence for each input occurrence. Use `feotest-build` 0.2.0 to compile these declarations.

## [0.8.0] - 2026-12-27

### Added

- Compile YAML contract and service declarations to typed Rust in the Cargo output directory with `feotest-build` 0.1.0. The compiler supports stock and custom judges, structured inputs, comparisons and experiment configurations.
- Measure and test share the declared confidence. Empirical criteria support criterion-specific risk claims and confidence. Latency commitments support explicit percentile ceilings and bounds derived from a measured baseline.

## [0.7.0] - 2026-12-26

### Changed

- The sentinel measurement macro in `feotest-macros` 0.2.1 preserves the declared service contract ID.
- Measure and sentinel output uses `mavai-baseline-1`. Regenerate stored `feotest-spec-1` baselines. A contract with structured inputs supplies `ServiceContract::baseline_input_key` for persistence. `service_name` identifies the invoked service when its name differs from the contract ID.
- A run with passing samples records descriptive latency even when the contract declares no latency constraint. Descriptive percentiles follow the methodology's sample minima.

## [0.6.0] - 2026-12-24

### Changed (breaking)

- `feotest-macros` 0.2.0 generates service contracts with the new `InvokeError` return type.

- **`ServiceContract::invoke` returns `Result<Self::Output, InvokeError>`**
  instead of `Result<Self::Output, Defect>`. `InvokeError::Undelivered`
  carries a delivery cause (`unreachable`, `client-deadline`,
  `peer-timeout`, `server-error`, `unusable-response`, `rate-limited`) or a
  rejection's status, and is a failed sample for every criterion, keyed
  `undelivered: <cause>`, while the run goes on; `InvokeError::Defect`
  aborts the run as `Defect` did. Every contract changes its signature
  line; `?` on a `Defect` still works, and an explicit
  `Err(Defect::new(..))` becomes `Err(Defect::new(..).into())`. A service
  answering 429 is therefore a failed sample with the cause `rate-limited`,
  not an abort. `Undelivered` and `DeliveryCause` move to `feotest::model`
  (still re-exported from `feotest::judging`).
- **`Cost::record(Usage)` replaces `Cost::record_tokens(u64)`.** A
  language-model call records `Usage::of(provider, model, input, output)`;
  a service that is not a language model records `Usage::unsplit(total)`.
  `Cost::new` takes the caller's name. A run keeps every call in one
  `TokenLedger`, a row per caller (the service or a judge) and model, read
  from `ContractExecutionResult::ledger()`; budgets compare against the
  caller's total, as before.
- **Every check of a criterion is evaluated.** Before, the first failing
  check ended the criterion for the sample. Now each check runs, in
  declaration order, each failure is recorded
  (`CriterionSampleResult::violations`; `reason()` is the first), and each
  is counted in the failure distribution, so a sample may add more than
  one entry to it. A criterion's pass rate and verdict do not change. A
  check with a side effect, or one that assumed an earlier check had
  passed, now runs where it did not before.
- `ServiceContract::Input` must be `'static`, and the engines evaluate a
  `Sample` (input, response, judged input, expected) through
  `Criteria::evaluate_sample`. `Criteria::evaluate(output, expected)`
  remains for criteria that read no input.
- `ExecutionEngine::run_contract` takes the judges' token budgets, and its
  sample closure returns `Result<SampleEvaluation, SampleAbort>`;
  `SampleEvaluation` gains the sample's service and judge tokens and its
  failed delivery, with `SampleEvaluation::new(results, elapsed)` for the
  common case.

### Added

- **Judged criteria.** A criterion's chain takes a judge beside
  `satisfies`: `judged_by(judge)` for the whole response, and
  `judged(Judging::by(judge).response(..).rubric(..))` for a chosen part
  of it, a rubric drawn from the input, or both. A judge
  (`feotest::judging::Judge`) reads the input as the contract's new
  `judged_input` gives it, the response and the rubric, and answers pass,
  fail or cannot-judge. Declaration order is evaluation order: a judge is
  not asked once a check before it has failed the trial, and is counted
  skipped, so a judge written after the cheap checks is paid for only on
  the responses that passed them. A contract with a judged criterion and
  no `judged_input` for some input is refused before the first sample.
- **`LanguageModelJudge`**, behind the new optional feature
  `language-model-judge` (which enables `ureq`): a judge backed by a
  language model, with `provider`, `model`, `system_prompt`,
  `request_template`, `temperature`, `top_p`, `max_tokens`, `deadline`,
  `retry`, `pacing` and `token_budget`. The endpoint and the credential
  come from the environment (`MAVAI_LLM_ENDPOINT`, `MAVAI_LLM_API_KEY` or
  the provider's own variable, `MAVAI_LLM_MODEL`). Three stock
  instructions are bundled (`judge/equivalent@1`,
  `judge/answers-the-question@1`, `judge/refused@1`). They are starting
  points and carry no claim of accuracy for any domain; a criterion that
  uses one against its statement about the rubric is refused in `build()`.
- **`ScriptedJudge`** answers from a closure, in the core crate, so a
  contract with a judged criterion is tested without a model or the
  feature.
- **`satisfies_per_input`**, with `ServiceContract::per_input`: a
  deterministic check that sees the input as well as the response.
- The user guide has a section on judged criteria (Part 5): declaring
  one, the cost of declaration order, undecided trials, configuring a
  judge, and holding a judge to a contract of its own.
- **Undecided trials are decided both ways.** A trial on which a judge gave
  no verdict, and no check failed, is undecided: never a pass and never a
  failure. A criterion's rule is applied with its undecided trials counted
  as fails and as passes (a baseline-derived criterion at the two extremes
  over the baseline's undecided trials and the test's); if the two agree
  that is the verdict, otherwise the row is INCONCLUSIVE with the cause
  `decided-by-judge-failures`. `CriterionRow` gains `undecided()` and
  `cause()`, and its total counts undecided trials. Early termination
  waits for both counts to agree. `measure` records undecided trials in
  the baseline beside successes and failures, whole-contract and per
  criterion.
- **A judge's tokens are its own.** They never count against the service's
  budgets or appear in its token figures. A judge may declare a token
  budget (`Judge::token_budget`, set on a language-model judge with
  `token_budget`); before each sample the run stops if one is spent, the
  termination names the judge (`TerminationInfo::budget_owner`), and the
  verdict, like every criterion's, is INCONCLUSIVE with the warning
  `JUDGE_BUDGET_EXHAUSTED`: nothing is decided at the truncated count.
- **A judge that cannot be used stops the run naming the judge**
  (`JudgeDefect`): "judge '<name>' cannot be used as configured: <error>;
  the run stopped". A probabilistic test then returns a record of what it
  had counted, with the termination reason `JUDGE_DEFECT` and no verdict
  (`VerdictRecord::is_stopped_on_judge_defect`), as a refused configuration
  does; `passed()` is false and every assertion on the record panics naming
  the judge. `VerdictRecord::is_refused` is true of a refused configuration
  only. An experiment panics. `Defect` carries the HTTP status where there
  was one.
- **The verdict record states what each judge did.** `CriterionRow::judges`
  has one `JudgeActivity` per judge the criterion names: its counts, its
  undelivered judgements by cause, the retries it used where it declares
  any, the first three errors, and its reasoning on the first three trials
  it failed, each with the count left out. `CostSummary::tokens` has a row
  per caller and model, the service's and the judges' told apart.
- A service's recorded duration is its invocation alone: a judge's time is
  never in it.
- **A judge is part of a run's identity.** Each judge a contract's criteria
  name is a configuration covariate, `judge:<name>`, valued by its
  fingerprint: in the baseline and its filename, in baseline selection, and
  in the verdict's disclosure. A changed judge fails selection; the warning
  names it and asks for a new measurement, and the baseline-derived
  criteria are INCONCLUSIVE. A run the baseline would size stops before the
  first sample instead. A judge's retry, pacing and token budget are not in
  the fingerprint; `Judge::configuration` states the full configuration,
  which `measure` records in the baseline's new `provenance` block, never
  compared. `CovariateDeclaration::judge(name)` declares the same covariate
  on a judge's own contract.

### Changed

- **Verdict XML moves to schema 1.12**, which is additive: a record without
  a judge changes only in its version, its `<tokens>` rows and, when its own
  budget ended the run, `on-exhausted`. A `<criterion>` states its
  `undecided` trials, the `cause` `decided-by-judge-failures` and one
  `<judge>` per judge; `<cost>` has a `<tokens>` row per caller and model;
  `<termination>` states `budget-owner`, `on-exhausted` and the reason
  `JUDGE_DEFECT`. A criterion with undecided trials states no
  `observed-rate`, and its record no `<statistics>` of it, since two counts
  decided it. Characters XML cannot carry are replaced in the XML and JUnit
  output.
- The baseline, explore and optimize files state the token rows
  (`cost.tokens`) and the judge whose budget ended the run
  (`execution.budgetOwner`); the explore and optimize files also state each
  criterion's `undecided` trials. Each is absent when there is nothing to
  state.
- `ExecutionEngine::run_contract` returns `Err(StoppedRun)`, which carries
  the `SampleAbort` and what the run had counted.
- **Verdict XML moves to schema 1.11**, and a zero-failures criterion is
  never presented as a rate or a threshold (Statistical Companion §1.4.5).
  Its `<criterion>` row states `mode="observational"` and its counts alone,
  no longer an `observed-rate`; `<statistics>` describe the first criterion
  a rule decided, so a zero-failures criterion declared first no longer
  hides a later criterion's statistics, and a test whose criteria are all
  zero-failures carries none. Such a test discloses its sample count alone,
  with no `sizing-approach` and no `sizing-declared-min-pass-rate` whatever
  the approach declares, and its `<provenance>` states the normative origin
  it declared, else `UNSPECIFIED`, rather than the empirical default.
  `<verdict>` names no single rule when a zero-failures criterion was
  decided by observation beside it.
- `CriterionRow` carries its `CriterionMode` (`inferential` or
  `observational`), and the console, JUnit, transparent-statistics and HTML
  output word a zero-failures criterion by its counts ("no failure in 300
  trials", "11 failures in 3000 trials") with no pass rate, threshold or
  approach; a mixed test's summary figure is its inferential criterion's.

### Conformance

- The vendored oracle catches up to mavai-R **v0.17.1**, with the verdict
  schema 1.12, the explore and optimize schemas, and the informational
  `judged_criterion_verdict` suite. Twenty-four of its 26 cases are asserted
  in full, its verdict and matching cases through the production path. The
  other two need optional checks, which feotest does not have, so the suite
  stays outside the committed scope and is still reported as unaddressed.
- The vendored oracle catches up to mavai-R **v0.16.3**, whose manifest
  changes only its fixture version, and vendors the informational
  `criterion_verdict_observational` suite: its zero-failures cases run
  through the production path, which asserts their `n_c` and `verdict`. The
  suite stays outside the committed scope, since feotest computes neither
  its `r_obs` diagnostic nor its `statement` wording, and is still reported
  as unaddressed.

- The vendored oracle catches up to mavai-R **v0.16.0**, which removes the
  per-criterion denominator policy (withdrawn since Statistical Companion
  1.3.1) from its informational suites. Only `manifest.json` and
  `cases.schema.json` change; no vendored case and no methodology version
  changes.

## [0.5.0] - 2026-10-24

### Changed (breaking)

- **A requirement under smoke intent is decided by its own rule**
  (Statistical Companion 1.7.1, §5.7.3): `compliance/smoke-exact-binomial`
  fails only on evidence that the service falls short (`P(K ≤ k | n, p_req) ≤
  alpha`) and passes once the count reaches the required pass, at every size;
  an explicit latency ceiling under smoke by
  `latency/smoke-compliance-exact-binomial`. An undersized smoke test no
  longer fails for want of size. Verification is unchanged.
- **Early termination reads the rule's required count**: a smoke run of
  requirements stops at the required pass or once it is out of reach
  (`ExecutionConfig::required_successes`).
- **Smoke decisions enter neither Type-I envelope** (§1.4.6):
  `DecisionRule::direction()` returns `Option<Direction>`, `None` for the
  smoke rules. `METHODOLOGY_VERSION` is 1.7.1; `evaluate_latency_compliance`
  takes the intent.
- **Smoke caveats and verdicts are worded for what they are.** `UNDERSIZED`
  says a PASS at this size is not evidence of compliance and gives the
  feasibility minimum; `SMOKE_NORMATIVE` says when FAIL is not possible at
  the size, or points to verification where the size could demonstrate
  compliance. The transparent statistics and the HTML report read a smoke
  PASS as no evidence of a shortfall and a smoke FAIL as one.
- **Verdict XML moves to schema 1.10**: the smoke rules are named with their
  required counts, and `<statistics>` carries a smoke criterion's lower-tail
  `@p-value`. Schema 1.9's optional run-control content is not emitted.

### Added

- **User guide**: how smoke decides a requirement, its required pass and its
  caveats; README and guide state methodology 1.7.1 and verdict XML 1.10.

### Conformance

- The vendored fixtures are re-pinned at mavai-R **v0.15.0**, adopting the
  smoke cases of `compliance_decision`, `latency_compliance_decision` and
  `verdict`; `verdict-1.10.xsd` replaces `verdict-1.8.xsd`, and records of
  real smoke runs validate against it.

- The vendored oracle catches up to mavai-R **v0.13.1**: the low-rate
  `regression/fisher` and `threshold_derivation` cases, which pass unchanged,
  and the additive `convergence.selection` of `mavai-optimize-1.schema.json`.

## [0.4.0] - 2026-10-07

Every assertion a test declares is enforced by default — functional and
latency, a stated requirement or a baseline — and one run-time setting,
`FEOTEST_ADVISORY`, makes the functional dimension, the latency dimension or
both advisory: decided by the same rules, reported, never failing the test
(Statistical Companion 1.6.0). The decision rules, cutoffs and sizes of
methodology 1.5.0 are unchanged; only which verdicts bind changes. A test
that consumed baseline-derived latency thresholds as warnings now fails on
them, and a test that relied on them being derived without asking must
declare them. There is no compatibility switch.

### Changed (breaking)

- **Every assertion is enforced unless the run makes its dimension
  advisory.** `FEOTEST_ADVISORY` takes `functional`, `latency`, or both as
  `functional,latency` (comma-separated, case-insensitive); unset or empty,
  everything is enforced, and any other value stops the test before a
  sample runs. It applies to every test of the run, the
  `#[probabilistic_test]` macro and sentinels included; there is no builder
  method or attribute for it. An advisory dimension is decided by its rules
  and recorded with its verdict, labelled advisory in the record, the
  console, the transparent statistics and the HTML report. The test verdict
  composes the enforced dimensions only (PASS when none is enforced), and an
  advisory decision enters neither the triggering list, the Type-I
  envelopes nor `single_decision_rule()`. `assert_contract()` and
  `assert_latency()` never panic on an advisory dimension, `assert_all()`
  checks the enforced ones, and every assertion still panics on a refused
  configuration: `TEST_LARGER_THAN_BASELINE` and `COMPLIANCE_INFEASIBLE`
  apply whatever the setting. Smoke intent is unaffected.

- **Baseline-derived latency thresholds are asserted where the contract
  declares them.** `LatencyCriterion::empirical().against_baseline(p)` (or
  `.against_baseline(p)` beside explicit `at_most` ceilings) asserts a
  percentile against the baseline the test consumes, decided by
  `latency/precedence`. A baseline's recorded latencies no longer assert
  every percentile the contract does not bound. A declared percentile
  without baseline latencies stops an enforced run before any sample runs.

- **An advisory latency constraint is decided by its rule.** It was a raw
  percentile comparison; it is now judged exactly as an enforced one.
  `EvaluationStatus` is `Pass`, `Fail` (was `StrictFail`), `Infeasible` or
  `Saturated`; `AdvisoryWarn` is withdrawn. `LatencyEvaluation::decision_rule()`
  and `verdict()` are no longer optional, and the evaluation has no mode;
  `LatencyDimension` gains `mode()`, its `verdict()` composes every
  evaluation, `enforced_verdicts()` becomes `constraint_verdicts()`, and
  `strict_violations()` / `advisory_violations()` are withdrawn. In
  `statistics::latency`, `LatencyMode`, `AdvisoryOutcome` and
  `LatencyOutcome` are withdrawn, `decide_nondegeneracy` no longer takes a
  mode (the gate follows the threshold source and the intent), and
  `advisory_percentile_pass` is `raw_percentile_pass`, deciding nothing.

- **Composition takes each dimension's mode.** `compose_overall_verdict`
  takes two `DimensionDecisions` (the decisions and the mode), and
  `OverallVerdict` gains `functional_mode()` and `latency_mode()`.
  `FunctionalAssessment` carries the functional dimension's mode
  (`mode()`, `with_mode()`); the JSON wire shape gains `mode` on the
  functional assessment and on the latency dimension.

- **Verdict XML moves to schema 1.8** and records state methodology 1.6.0:
  `<composite @mode>` and `<latency @mode>` (`enforced` or `advisory`), an
  evaluation's `status` is its rule's outcome with its rule always stated,
  and the evaluation `mode`, `STRICT_FAIL`, `ADVISORY_WARN`,
  `strict-violations` and `advisory-violations` are withdrawn. The verdict
  states a rule only when one rule decided every enforced dimension.

- **A missing baseline no longer stops a run in an advisory dimension.** A
  baseline-derived criterion or latency constraint without its baseline is
  INCONCLUSIVE there (a sized plan still needs a baseline to size the run),
  and an advisory functional dimension never ends a run early while a
  latency constraint still needs its samples. Planning warnings now cover
  every latency constraint.

### Removed

- `FEOTEST_LATENCY_ENFORCE`, the advisory default for baseline-derived
  latency thresholds, `ContractTest::enforce_baseline_latency`,
  `LatencyEnforcementMode` and `resolved_mode_from_env`, without a
  deprecation path.

### Added

- `feotest::verdict::AssertionEnforcement` (the run's mode per dimension,
  resolved from `FEOTEST_ADVISORY`), `feotest::verdict::EnforcementMode`,
  and `LatencyCriterion::empirical()` / `against_baseline()` /
  `is_against_baseline()`.
- **User guide**: "Enforced and advisory assertions" — the switch, what
  advisory means, and when to use it (a development machine significantly
  slower than the environment a latency requirement was written for).

### Conformance

- The vendored fixtures and interchange schema are re-pinned at mavai-R
  **v0.12.0** from the `cases-v0.12.0.zip` and `interchange-v0.12.0.zip`
  release assets; `verdict-1.8.xsd` replaces `verdict-1.7.xsd`. Every case
  is adopted: the test verdict's switch cases (the `advisory` input and the
  binding `functional_mode` and `latency_mode`), the non-degeneracy cases
  without an enforcement input, and `raw_percentile_pass`. Records from real
  runs and an advisory record validate against the schema. Conformance
  stands at 495 of 495 family-mandatory binding assertions and 356 of 356 in
  scope.

## [0.3.1] - 2026-09-30

The verdict record now states, on each criterion, the smallest count that
would have passed, as the mavai-R v0.11.2 verdict schema defines it. No
rule, cutoff, size or verdict changes.

### Added

- **`required-pass` on the verdict XML criterion row.** Every criterion
  decided by a pass-rate rule states the smallest passing count under that
  rule — the Fisher cutoff for `regression/fisher`, `k_min` for
  `compliance/exact-binomial` — so the row passes iff `pass` reaches it.
  The count is the one the rule decided with, never recomputed from
  `threshold` (which for a compliance criterion is the requirement, not the
  bar). A compliance criterion whose design is too small for any count to
  pass carries no `required-pass`. The same count is available as
  `RuleEvidence::required_pass` and `StatisticalAnalysis::required_pass`.

### Conformance

- The vendored fixtures and interchange schemas are re-pinned at mavai-R
  **v0.11.2** from the `cases-v0.11.2.zip` and `interchange-v0.11.2.zip`
  release assets. Every vendored case file is byte-identical to v0.11.1;
  only the manifest's `fixtureVersion` moves. `verdict-1.7.xsd` gains the
  optional `required-pass` attribute, and records from real runs — two
  criteria under both rules, a saturated latency evaluation, and a
  requirement no count can pass beside a regression criterion — validate
  against it, each row's `required-pass` checked against the engine's
  cutoff or `k_min` and against its verdict. Conformance stands at 445 of
  445 family-mandatory binding assertions and 359 of 359 in scope.

## [0.3.0] - 2026-09-28

Every verdict is now decided by the decision rules of Statistical Companion
1.5.0 (methodology 1.5.0), conformance-tested against the mavai-R v0.11.1
fixtures: 445 of 445 family-mandatory binding assertions and 359 of 359 in
this crate's scope. Cutoffs, sample sizes and verdicts change: a test that
passed under 0.2 may fail, pass at a different size, come back INCONCLUSIVE,
or be refused before it runs. There is no compatibility switch; re-run your
tests. Historical verdicts are reproducible from the 0.2.0 release.

### Changed (breaking)

- **A baseline-derived criterion is decided by `regression/fisher`.** The
  one-sided Fisher exact test of the test's successes against the
  baseline's, as an integer cutoff derived from the baseline's counts at the
  test's own size, replaces the Wilson-bound cutoff (whose false-alarm rate
  was not controlled when the baseline was itself a sample) and its
  perfect-baseline special case. The record states what the design can
  detect: the size at the assumed common rate, the minimum detectable
  degradation (the inversion of the design power at 80%), and — for a sized
  run — the design power and the resolved power at the design alternative
  rate, named apart.

- **A declared requirement is decided by `compliance/exact-binomial`.** A
  `Criterion::meeting().pass_rate(p)` criterion passes when at least the
  smallest count the exact one-sided binomial test accepts succeeds, where it
  used to pass when the run's Wilson lower bound cleared `p`. The feasibility
  minimum becomes `⌈ln alpha / ln p⌉` (a 0.95 requirement needs 59 samples at
  95% confidence); `feasibility_check(samples, target, alpha)` reports it
  under the criterion `exact_binomial_pass_possible`. Experiment-time
  normative judgement uses the same rule.

- **An invalid configuration is refused whole, before any sample runs.** A
  test planned larger than a baseline it consumes (`TEST_LARGER_THAN_BASELINE`,
  judged for every baseline-derived criterion and enforced baseline-derived
  latency constraint, whatever the intent), and — under verification — a
  requirement or explicit latency ceiling no outcome of the planned size can
  demonstrate (`COMPLIANCE_INFEASIBLE`), refuse the whole configuration, with
  every applicable error reported in that fixed order. A refused test still
  returns a `VerdictRecord`: the configuration errors, no verdict, no sample
  executed, and the termination reason `CONFIGURATION_REFUSED`. This replaces
  the panic on an infeasible verification run. A requirement alone has no
  upper test size; a smoke run of an undersized requirement runs and cannot
  pass.

- **The record's verdict is the test verdict `V_test`.** The functional
  criteria compose by one structural rule — PASS if all pass, FAIL if any
  fails, INCONCLUSIVE otherwise (a FAIL now dominates an INCONCLUSIVE) — and
  the same rule composes them with the enforced latency constraints; advisory
  latency never enters it. `VerdictRecord::verdict()` returns
  `Option<Verdict>` (`None` for a refusal) and the record gains
  `methodology_version()`, `configuration_errors()`, `triggering()` (what
  decided a FAIL or an INCONCLUSIVE), `envelopes()` (the Type-I envelopes by
  direction), `single_decision_rule()` and `confidence_level()`.
  `FunctionalAssessment::new` takes only the rows and derives the composite.

- **Latency is decided after the run, by the rule for its threshold source.**
  An explicit ceiling is a requirement decided by
  `latency/compliance-exact-binomial` — the count of successful latencies at
  or below it — at the latency criterion's confidence
  (`LatencyCriterion::confidence`, default 0.95). A baseline-derived threshold
  is decided by `latency/precedence`: the baseline latency at the smallest
  rank an undegraded service would exceed with probability at most alpha, for
  the test's own count of successful latencies; when no rank achieves that,
  the evaluation is `SATURATED`, has no threshold, and is INCONCLUSIVE. It
  replaces the order-statistic confidence bound derived before the run. The
  pre-run existence and non-degeneracy checks of enforced constraints are now
  warnings with a planning figure (`LATENCY_SATURATION_EXPECTED`,
  `LATENCY_DEGENERATE_EXPECTED`), never refusals. Evaluations carry their
  rule, their confidence and the within-threshold counts; the dimension
  carries `V_latency`. The latency population is unchanged: the samples that
  passed every functional criterion.

- **Risk-driven sizing is resolved sizing against the observed baseline.**
  `ThresholdApproach::RiskDriven { minimum_acceptable_rate, .. }` becomes
  `RiskDriven { design_alternative_rate, .. }`: the true rate at which the
  test is to reach its target power, not a tolerance — the test still flags
  any degradation it can see. The run size is the smallest from which the
  resolved power stays at the target for every larger test up to the
  baseline's size; a baseline too small for that is refused
  (`BASELINE_TOO_SMALL`). `ConfidenceFirst` is the same sizing with the
  design alternative rate stated as `baseline rate − min_detectable_effect`,
  replacing the fixed-threshold closed form. `ThresholdFirst` against a
  baseline discloses the implied alpha of its declared cutoff (§6.3) instead
  of an implied confidence. The disclosure key `sizing-tolerated-rate`
  becomes `sizing-design-alternative-rate`, and the detectable rate is the
  resolved one.

- **Verdict XML moves to schema 1.7.** Every record states
  `methodology-version`; criterion rows, strict latency evaluations and — when
  one rule decided the whole test — the `<verdict>` name their versioned
  decision rule; a refused record carries `configuration-error` and no
  `value`; a saturated latency evaluation carries status `SATURATED` and no
  `threshold-ms` or `baseline-rank`; `<statistics>` gains the regression
  disclosures and loses the z-test statistic and p-value. The JSON wire shape
  of `VerdictRecord` changes accordingly (`statisticalAnalysis` carries the
  rule and its evidence). The HTML report shows the rules and refusals.

- **The statistics API is replaced, not extended.** Withdrawn:
  `statistics::threshold` (`derive_sample_size_first`,
  `derive_threshold_first`), `statistics::sample_size`,
  `statistics::evaluator`, `latency::derive_latency_threshold`,
  `risk_driven_sizing::{self_consistent_power, required_sample_size,
  detectable_rate}`, and the types `DerivedThreshold`, `DerivationContext`,
  `DecisionCutoff`, `OperationalApproach`, `SampleSizeRequirement`,
  `VerdictWithConfidence` and `ResolvedLatencyThreshold`;
  `StatisticalAnalysis::new` takes the rule's evidence and `with_test_results`
  is gone. `TestIntent` and `Verdict` now live in the statistics core
  (`statistics::rules`, `statistics::decision`) and are re-exported from
  `model` and `verdict` as before. `ConfidenceLevel::alpha` returns the level
  as the decimal it was written as (`0.95` gives exactly `0.05`).

### Added

- **The four decision rules and their exact computations**:
  `statistics::regression` (the Fisher cutoff, its size, design and resolved
  power, minimum detectable degradation, resolved detectable rate, implied
  alpha), `statistics::compliance` (the smallest passing count, the
  feasibility minimum, the Clopper–Pearson lower bound, compliance sizing with
  a declared, margin or midway design alternative), `statistics::latency`
  (the precedence rank and threshold, the latency compliance decision, the
  pre-run planning and post-run non-degeneracy gates), `statistics::decision`
  (one criterion under its rule, the structural composite, the Type-I
  envelopes, the test verdict) and `statistics::rules` (the rule identifiers,
  the methodology version, the configuration errors).
- **The exact-boundary convention** (`statistics::exact`, Companion §10.6): a
  probability within a relative guard band of 1e-9 of alpha is recomputed in
  exact rational arithmetic from the declared inputs, and the inclusive rule
  is applied to the exact value. Adds the `num-bigint` dependency.
- **Per-criterion confidence**: `.confidence(level)` on a criterion builder
  decides that criterion at its own level — as when a requirement and a
  baseline over the same postconditions are judged at different levels, as
  two criteria each with its own rule and verdict.
- **Design and resolved sizing** of the regression rule
  (`risk_driven_sizing::{design_required_samples, design_power_at,
  design_detectable_rate, resolved_sizing, resolved_cutoffs,
  check_sizing_domain}`) with the refusal categories `ZERO_BASELINE`,
  `ALTERNATIVE_NOT_BELOW_BASELINE`, `TEST_LARGER_THAN_BASELINE` and
  `BASELINE_TOO_SMALL`.
- **User guide**: advice not to sort input samples by difficulty or any other
  characteristic — inputs are cycled in list order, so a run that covers only
  part of a sorted list measures a different mix from its baseline — and the
  approaches, intent, refusals and latency rules as they now stand.

### Conformance

- The vendored fixtures in `tests/conformance/` are re-pinned at mavai-R
  **v0.11.1** (fixture schema 2, methodology 1.5.0), byte-identical to the
  `cases-v0.11.1.zip` release asset; the manifest's methodology version and
  decision rules are checked against what this crate implements rather than
  stated. The scope adds `threshold_derivation`, `latency_percentile`,
  `latency_percentile_minimums` and `latency_compliance_decision`
  (`feasibility` and `power_analysis` are now family-mandatory);
  `latency_threshold_bootstrap` is withdrawn with the 1.4.1 rules. The
  pass-rate decision suites run through the production verdict path,
  refusals included. The vendored interchange schemas are re-pinned at the
  `interchange-v0.11.1.zip` asset: `verdict-1.7.xsd` replaces
  `verdict-1.2.xsd`, and the emitted records — decided, two-criteria,
  saturated and refused — validate against it. Report snapshots take their
  numbers from named oracle fixture cases.

## [0.2.0] - 2026-07-17

### Changed

- **Canonical interchange schema for optimization output (breaking).**
  Optimize runs now emit the mavai family's canonical `mavai-optimize-1`
  format in place of the `feotest-spec-1` shape: `serviceContractId`
  replaces the legacy `useCaseId` wire name, each iteration carries its
  full descriptive observation (per-criterion tallies, failure
  distributions, cost, and the gated value-or-absent latency
  percentiles — most are absent at optimization's small per-iteration
  counts, which is the minimum-sample gate working), factor values land
  in a `factors` mapping (a struct factor as its own mapping, a scalar
  factor under the key `factor`), and the convergence block restates
  the selected optimum's score and factors, cross-checked by the
  interchange conformance test against the pinned published schema.
  The `mavai optimize` report renders these documents directly.

### Added

- **Risk-driven sizing.** Declare a risk appetite and let the framework
  derive the sample size: the `RiskDriven` threshold approach expresses
  the confidence-first design — the stipulated pass rate, the
  detectable margin, and the tolerated error risks in, the required `n`
  out, computed by bisection over the exact binomial design and
  conformance-locked to the oracle's risk-driven sizing suite. The HTML
  report discloses the run's sizing design; latency strips render five
  named landmarks in place of bars.

- **Named scorers, stated in the optimize artefact.** `Scorer` gains an
  optional identity (`Scorer::name`, default `None`) and a built-in
  named implementation, `ObservedPassRate`, which scores each iteration
  by the observed pass rate the artefact's statistics block states.
  A named scorer is stated in the artefact's additive `scorer` field
  (e.g. `scorer: observed-pass-rate`) so downstream consumers can label
  what the score measures; a bespoke unnamed scorer leaves the field
  absent. `OptimizeResult` additionally exposes the per-iteration
  descriptive observations (`observations()`) and the scorer's name
  (`scorer_name()`).

### Removed

- **The exploration comparison HTML renderer.** Rendering exploration
  artefacts is now the job of the family's shared `mavai` tool
  (`mavai explore <dir>`), whose public binaries for macOS, Linux, and
  Windows are downloadable from
  <https://github.com/mavai-org/mavai/releases>. `ExploreHtmlReportWriter`
  is deleted without a deprecation cycle because it never shipped in any
  release — it existed only on unreleased main. This crate keeps the emit
  side: the canonical exploration artefacts and their conformance tests
  are unchanged, and the test-suite verdict HTML report
  (`HtmlReportWriter`) is untouched.

### Changed (breaking artefact format)

- **Artefact key discipline, and the redesigned failure distribution.**
  Emitted exploration and optimization artefacts follow the mavai
  family's interchange key discipline (vendored conformance snapshot
  re-pinned at mavai-R v0.9.0): `failureDistribution` is now a
  *sequence* of `{condition, inputIndex?, inputExcerpt?, count}`
  entries (previously a mapping keyed by check name), each failed
  trial attributed to its first failing condition so counts sum to the
  stated failures; every free-text identity and mapping key is bounded
  at 256 characters, over-long identities truncated to a distinct
  prefix-plus-hash form; and result-projection values are escaped with
  genuine YAML escapes (the previous Debug-style escaping could emit
  `\u{..}` forms that are not valid YAML). A conformance test drives a
  >1,024-character input end to end: emitted documents must parse in a
  spec-strict YAML parser and validate against the pinned schemas.

- **Exploration output is now the family's canonical `mavai-explore-1`
  interchange format.** The per-configuration YAML sheds the crate-local
  schema: `schemaVersion` is `mavai-explore-1`; `useCaseId` becomes
  `serviceContractId`; `executionContext` becomes `factors`; per-criterion
  tallies are keyed `observedPassRate`/`pass`/`fail`; and the `latency`
  block carries its basis (`passing-samples`), the contributing/total
  sample counts, and the **stated** percentiles — `p50Ms`/`p95Ms`/`p99Ms`
  emitted value-or-absent under this crate's minimum-sample gates —
  alongside the sorted passing durations.
  `ExploreSpecWriter::write_one` and the previous `feotest-spec-1`
  exploration shape are superseded; verdict XML, baseline specs, and
  optimize output are untouched.

### Added

- **Interchange conformance tests.** Emitted exploration artefacts are
  validated against the vendored copy of the published `mavai-explore-1`
  JSON Schema (`tests/conformance/interchange/`, pinned per family schema
  release), plus the semantic obligations the schema cannot express
  (latency-vector sortedness, percentile gating). Emitted verdict XML is
  now validated against the vendored published `verdict-1.2.xsd` via
  `xmllint` (skipped gracefully where not installed) — previously it was
  checked only against this crate's own snapshots.

- **Exploration comparison HTML report.** `ExploreHtmlReportWriter` renders a
  single self-contained page over a directory of exploration YAMLs
  (`<root>/<service>/*.yaml`): an overview of services with their best
  configuration, and per service a ranked leaderboard (observed rate, then
  median passing latency, then average cost — with a presentational
  "too close to call" marker between equally-reliable configurations whose
  medians are within 5%), a per-criterion comparison matrix over the union of
  criteria, and per-configuration latency-distribution strips with the median
  marked. No JavaScript, no external assets; every number is read from the
  spec or is a nearest-rank percentile over the recorded passing latencies.
- **Richer exploration YAML.** Each per-configuration exploration spec now
  additionally carries its `configuration` display name, per-criterion
  tallies (`statistics.criteria.<name>`: observed / successes / failures /
  failure distribution), and the sorted passing-trial durations
  (`latency.sortedPassingLatenciesMs`). All three are additive and optional —
  existing `feotest-spec-1` files parse unchanged. `ExploreSpecWriter::write_one`
  gains a `projections` parameter to source the latency detail.

- **Normative judgement at experiment time.** A measure experiment over a
  contract that declares normative criteria
  (`Criterion::meeting().pass_rate(..)`) now judges each one against its
  stipulated threshold using the run's own samples — the one-sided Wilson
  lower bound at the run's sample count, at the framework's default 95%
  confidence. The judgement (met / failed / unsupportable-with-feasible-
  minimum) is rendered in the experiment's output, recorded per criterion in
  the baseline spec's additive, optional `normativeJudgement` block, and
  exposed on `MeasureResult::judgements()`. Empirical criteria remain
  unjudged at experiment time. `run()`'s completion semantics are unchanged —
  it never fails on a failed judgement; the new `assert_meets()` terminal
  (mutually exclusive with `run()`) performs the same run and persistence,
  then fails the test case on a failed judgement (`normative judgement
  failed`) and on an unsupportable one under distinct wording
  (`unsupportable judgement at this sample size`, stating the feasible
  minimum), with the baseline spec on disk before any failure
  propagates. Existing `feotest-spec-1` files parse unchanged; threshold
  derivation and spec resolution ignore the new block.

## [0.1.2] - 2026-06-10

### Added

- **Reference-matching criteria.** A criterion can now
  judge each sample's output against a per-sample *expected* value supplied by
  the contract, rather than only intrinsic postconditions. `ServiceContract`
  gains an `expected(&input) -> Option<Output>` method (defaulted to `None`)
  that surfaces the per-sample reference; `Criterion`'s builder gains
  `matching(matcher)` and `matching_equality()`, which route the actual output
  and the expected value through a matcher and fail the sample with a named
  violation on mismatch. Purely additive — existing postcondition-based criteria
  and contracts are unaffected, and a contract that does not override `expected`
  behaves exactly as before.

## [0.1.1] - 2026-06-08

### Changed

- **Verdict-XML namespace `http://javai.org/verdict/1.0` →
  `http://mavai.org/verdict/1.0` (breaking interchange change).** The
  verdict-XML wire namespace and the HTML report stylesheet move off
  `javai.org` to complete the family rename, in lockstep with punit. Only the
  namespace host changes; the schema shape is unchanged. Consumers parsing the
  emitted verdict XML by namespace must update. (Released as a patch version by
  project decision despite the breaking nature; note that `feotest = "0.1"`
  dependents will pick this up automatically.)

## [0.1.0] - 2026-05-31

First public release on crates.io.

### Added

- **Statistics and inference core.** Wilson score confidence intervals,
  threshold derivation, feasibility/power analysis, and verdict evaluation
  for proportions, validated against the mavai-R statistical oracle by a
  conformance suite.
- **Contract-driven probabilistic testing.** Define success/failure
  criteria for a stochastic service and assess whether it meets a
  pass-rate threshold over repeated trials.
- **Latency dimension.** Percentile-based latency thresholds alongside
  the proportion criteria.
- **Sentinels and experiments.** Authoring surface for tests plus
  measure/explore/optimize experiment workflows for establishing
  empirical baselines.
- **Reporting.** Console, HTML, JUnit, and XML verdict output.

### Changed (license)

- **Relicensed from Attribution Required License (ARL-1.0) to
  Apache License, Version 2.0.** All source, `Cargo.toml`
  metadata, and documentation now reference Apache 2.0. The
  `LICENSE` and `NOTICE` files at the crate root carry the
  canonical text. Versions of feotest published prior to this
  change remain available under their original ARL-1.0 terms;
  the relicense applies from this release forward.
- **Contributions now governed by the Developer Certificate of
  Origin (DCO).** The DCO 1.1 text is committed verbatim as
  `dco.txt`; `CONTRIBUTING.md` documents the `git commit -s`
  sign-off requirement. A GitHub Actions workflow
  (`.github/workflows/dco.yml`) blocks unsigned commits on pull
  requests. No separate contributor agreement is required —
  Apache 2.0 §5 (inbound = outbound) combined with the per-commit
  DCO sign-off carries the legal weight.
