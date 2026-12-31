//! The common execution engine for all experiment types and probabilistic tests.

use std::collections::BTreeMap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use crate::controls::{Cost, ExecutionConfig, RunBudget, TokenLedger, TokenRecorder};
use crate::criteria::{
    Criteria, CriteriaCounts, CriterionSampleResult, JudgeCheck, JudgeCheckOutcome, Sample,
    TrialPosition,
};
use crate::judging::JudgeDefect;
use crate::model::{
    CostSummary, Defect, ExecutionSummary, InvokeError, SampleAggregate, TerminationInfo,
    TerminationReason, TokenCallerKind, Undelivered,
};
use crate::service_contract::ServiceContract;

/// Result of an execution run.
#[derive(Debug)]
pub struct ExecutionResult {
    aggregate: SampleAggregate,
    summary: ExecutionSummary,
    token_recorder: TokenRecorder,
}

impl ExecutionResult {
    /// The sample aggregate (successes, failures, distributions).
    #[must_use]
    pub const fn aggregate(&self) -> &SampleAggregate {
        &self.aggregate
    }

    /// The execution summary.
    #[must_use]
    pub const fn summary(&self) -> &ExecutionSummary {
        &self.summary
    }

    /// The token recorder used during execution.
    #[must_use]
    pub const fn token_recorder(&self) -> &TokenRecorder {
        &self.token_recorder
    }
}

/// One sample's evaluation: its results, its invocation's time, its tokens.
///
/// The results are every criterion's per-sample result; the time is the
/// wall-clock time of the service invocation alone, used for latency
/// percentiles over passing samples; the tokens are the service's and the
/// judges', kept apart.
#[derive(Debug, Clone)]
pub struct SampleEvaluation {
    /// The per-criterion results for this sample, in declaration order.
    pub results: Vec<CriterionSampleResult>,
    /// How long the service invocation took. It never includes the
    /// evaluation of the criteria, judges included.
    pub elapsed: Duration,
    /// What the service's invocation recorded: the service's own account.
    pub service_tokens: TokenLedger,
    /// What the judges spent on this sample, each under its own name.
    pub judge_tokens: TokenLedger,
    /// The service's failed delivery, when nothing usable came back.
    pub undelivered: Option<Undelivered>,
}

impl SampleEvaluation {
    /// A sample's results and the time its invocation took, with no tokens
    /// spent and the response delivered.
    #[must_use]
    pub const fn new(results: Vec<CriterionSampleResult>, elapsed: Duration) -> Self {
        Self {
            results,
            elapsed,
            service_tokens: TokenLedger::new(),
            judge_tokens: TokenLedger::new(),
            undelivered: None,
        }
    }
}

/// What stops a run part-way: the service, or a judge, that cannot be used
/// as configured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SampleAbort {
    /// The service's invocation returned a defect, or panicked.
    Service(Defect),
    /// A judge cannot be used as configured.
    Judge(JudgeDefect),
}

impl SampleAbort {
    /// The message a stopped run reports, naming the run's kind (`run`,
    /// `measure experiment`, and so on).
    #[must_use]
    pub fn describe(&self, run: &str) -> String {
        match self {
            Self::Service(defect) => format!("service invocation aborted the {run}: {defect}"),
            Self::Judge(defect) => format!("{defect}; the {run} stopped"),
        }
    }
}

impl From<Defect> for SampleAbort {
    fn from(defect: Defect) -> Self {
        Self::Service(defect)
    }
}

impl From<JudgeDefect> for SampleAbort {
    fn from(defect: JudgeDefect) -> Self {
        Self::Judge(defect)
    }
}

impl fmt::Display for SampleAbort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.describe("run"))
    }
}

impl std::error::Error for SampleAbort {}

/// A run stopped part-way: what stopped it, and what it had counted.
#[derive(Debug)]
pub struct StoppedRun {
    abort: SampleAbort,
    so_far: Box<ContractExecutionResult>,
}

impl StoppedRun {
    /// What stopped the run.
    #[must_use]
    pub const fn abort(&self) -> &SampleAbort {
        &self.abort
    }

    /// What the run had counted. Its summary counts the sample it stopped
    /// on as executed, and as neither a success nor a failure; when a judge
    /// could not be used, that trial is undecided on the criterion the judge
    /// was asked for.
    #[must_use]
    pub const fn so_far(&self) -> &ContractExecutionResult {
        &self.so_far
    }

    /// What stopped the run, and what it had counted.
    pub(crate) fn into_parts(self) -> (SampleAbort, Box<ContractExecutionResult>) {
        (self.abort, self.so_far)
    }

    /// The message a stopped run reports; see [`SampleAbort::describe`].
    #[must_use]
    pub fn describe(&self, run: &str) -> String {
        self.abort.describe(run)
    }
}

impl fmt::Display for StoppedRun {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.abort.fmt(f)
    }
}

impl std::error::Error for StoppedRun {}

/// Takes one sample of a contract: invokes the service, timing the
/// invocation alone, then evaluates every criterion on what came back.
///
/// A failed delivery is a failed sample for every criterion, keyed by its
/// cause, and no judge is asked.
///
/// # Errors
///
/// [`SampleAbort::Service`] on the service's defect;
/// [`SampleAbort::Judge`] on a judge's.
pub fn sample_contract<C: ServiceContract>(
    contract: &C,
    criteria: &Criteria<C::Output>,
    input: &C::Input,
) -> Result<SampleEvaluation, SampleAbort>
where
    C::Output: 'static,
{
    let mut cost = Cost::new(contract.id());
    sample_with_cost(contract, criteria, input, &mut cost)
}

pub(super) fn sample_with_cost<C: ServiceContract>(
    contract: &C,
    criteria: &Criteria<C::Output>,
    input: &C::Input,
    cost: &mut Cost,
) -> Result<SampleEvaluation, SampleAbort>
where
    C::Output: 'static,
{
    let start = Instant::now();
    let invoked = contract.invoke(input, cost);
    let elapsed = start.elapsed();
    let service_tokens = std::mem::take(cost.ledger());
    let output = match invoked {
        Ok(output) => output,
        Err(InvokeError::Defect(defect)) => return Err(SampleAbort::Service(defect)),
        Err(InvokeError::Undelivered(undelivered)) => {
            return Ok(SampleEvaluation {
                results: criteria.undelivered(&undelivered, input),
                elapsed,
                service_tokens,
                judge_tokens: TokenLedger::new(),
                undelivered: Some(undelivered),
            });
        }
    };
    let expected = contract.expected(input);
    let sample = Sample::new(input, &output)
        .judged_input(contract.judged_input(input))
        .expected(expected.as_ref());
    let mut judge_tokens = TokenLedger::new();
    let results = criteria.evaluate_sample(&sample, &mut judge_tokens)?;
    Ok(SampleEvaluation {
        results,
        elapsed,
        service_tokens,
        judge_tokens,
        undelivered: None,
    })
}

/// The token budgets the judges of a contract declare, by judge name.
#[must_use]
pub fn judge_budgets<O: 'static>(criteria: &Criteria<O>) -> Vec<(String, u64)> {
    criteria
        .judges()
        .iter()
        .filter_map(|judge| {
            judge
                .token_budget()
                .map(|budget| (judge.name().to_owned(), budget))
        })
        .collect()
}

pub struct JudgeLimit {
    charge: u64,
    name: String,
    tokens: Option<u64>,
    time: Option<Duration>,
    partial: bool,
}

pub fn judge_limits<O: 'static>(criteria: &Criteria<O>) -> Vec<JudgeLimit> {
    criteria
        .judges()
        .iter()
        .filter(|j| j.token_budget().is_some() || j.time_budget().is_some())
        .map(|j| JudgeLimit {
            charge: j.token_charge(),
            name: j.name().into(),
            tokens: j.token_budget(),
            time: j.time_budget(),
            partial: j.evaluates_partial(),
        })
        .collect()
}

/// Result of a contract-driven execution run: the per-criterion tallies
/// alongside the composite aggregate and the run summary.
#[derive(Debug)]
pub struct ContractExecutionResult {
    pub(crate) inputs: Vec<crate::spec::common::InputExcerpt>,
    pub(crate) indexed_failures: BTreeMap<(u32, String), u32>,
    aggregate: SampleAggregate,
    criteria_counts: CriteriaCounts,
    summary: ExecutionSummary,
    token_recorder: TokenRecorder,
    ledger: TokenLedger,
    undelivered: BTreeMap<String, u32>,
}

impl ContractExecutionResult {
    /// The composite aggregate (a sample succeeds iff every criterion passed).
    #[must_use]
    pub const fn aggregate(&self) -> &SampleAggregate {
        &self.aggregate
    }

    /// The per-criterion pass/fail tallies.
    #[must_use]
    pub const fn criteria_counts(&self) -> &CriteriaCounts {
        &self.criteria_counts
    }

    /// The execution summary.
    #[must_use]
    pub const fn summary(&self) -> &ExecutionSummary {
        &self.summary
    }

    /// The token recorder used during execution.
    #[must_use]
    pub const fn token_recorder(&self) -> &TokenRecorder {
        &self.token_recorder
    }

    /// Every token the counted samples spent, one row per caller (the
    /// service or a judge) and model.
    #[must_use]
    pub const fn ledger(&self) -> &TokenLedger {
        &self.ledger
    }

    /// The samples the service failed to deliver, by delivery cause.
    #[must_use]
    pub const fn undelivered_by_cause(&self) -> &BTreeMap<String, u32> {
        &self.undelivered
    }
}

/// The common execution engine.
///
/// Drives trial execution with warmup, input cycling, budget enforcement,
/// pacing, and early termination.
pub struct ExecutionEngine;

impl ExecutionEngine {
    /// Runs a contract-driven sampling: the `sample` closure invokes the
    /// service and judges its response, returning one [`SampleEvaluation`] per
    /// call. Warmup, input cycling, budget enforcement, pacing, and early
    /// termination are all applied around that closure.
    ///
    /// Each sample is wrapped in [`catch_unwind`]: a caught panic, like an
    /// explicit `Err(SampleAbort)`, **aborts** the run: the engine stops and
    /// returns the abort rather than judging the sample. A failed delivery
    /// and a malformed-but-received response are not aborts: the closure
    /// returns them as counted criterion failures.
    ///
    /// A sample counts as a composite success iff **every** criterion passed,
    /// and as undecided iff none failed and a judge gave no verdict; that
    /// composite drives the aggregate tally, the passing-sample latencies, and
    /// early termination, while the per-criterion tallies are accumulated
    /// separately.
    ///
    /// The service's tokens count against the service's budgets; each judge's
    /// against its own, from `judge_budgets` (judge name and token budget).
    /// Before each sample the run stops if any is exhausted, and the
    /// termination names a judge whose budget ran out.
    ///
    /// # Errors
    ///
    /// Returns a [`StoppedRun`], with the [`SampleAbort`] and what the run had
    /// counted, when any sample (warmup or counted) yields an abort.
    ///
    /// # Panics
    ///
    /// Panics if `inputs` is empty.
    pub fn run_contract<I, F>(
        config: &ExecutionConfig,
        inputs: &[I],
        token_recorder: &TokenRecorder,
        run_budget: Option<&RunBudget>,
        judge_budgets: &[(String, u64)],
        sample: F,
    ) -> Result<ContractExecutionResult, StoppedRun>
    where
        F: FnMut(&I) -> Result<SampleEvaluation, SampleAbort>,
    {
        let limits: Vec<_> = judge_budgets
            .iter()
            .map(|(name, n)| JudgeLimit {
                charge: 0,
                name: name.clone(),
                tokens: Some(*n),
                time: None,
                partial: false,
            })
            .collect();
        Self::run_with_limits(config, inputs, token_recorder, run_budget, &limits, sample)
    }

    pub(crate) fn run_with_limits<I, F>(
        config: &ExecutionConfig,
        inputs: &[I],
        token_recorder: &TokenRecorder,
        run_budget: Option<&RunBudget>,
        judge_budgets: &[JudgeLimit],
        mut sample: F,
    ) -> Result<ContractExecutionResult, StoppedRun>
    where
        F: FnMut(&I) -> Result<SampleEvaluation, SampleAbort>,
    {
        Self::run_positioned(
            config,
            inputs,
            token_recorder,
            run_budget,
            judge_budgets,
            |_, input| sample(input),
        )
    }

    pub(super) fn run_positioned<I, F>(
        config: &ExecutionConfig,
        inputs: &[I],
        token_recorder: &TokenRecorder,
        run_budget: Option<&RunBudget>,
        judge_budgets: &[JudgeLimit],
        mut sample: F,
    ) -> Result<ContractExecutionResult, StoppedRun>
    where
        F: FnMut(Option<TrialPosition>, &I) -> Result<SampleEvaluation, SampleAbort>,
    {
        assert!(!inputs.is_empty(), "inputs must not be empty");
        let input_count = u32::try_from(inputs.len()).expect("the input count fits in u32");

        for i in 0..config.warmup() {
            let input = &inputs[i as usize % inputs.len()];
            let warmup =
                invoke_sample(&mut |input| sample(None, input), input).map_err(|abort| {
                    RunProgress::default().stopped(
                        config,
                        token_recorder,
                        run_budget,
                        Instant::now(),
                        abort,
                        None,
                    )
                })?;
            token_recorder.record(warmup.service_tokens.total());
        }

        let start = Instant::now();
        let mut progress = RunProgress::default();
        let mut termination = TerminationInfo::new(TerminationReason::Completed);

        for i in 0..config.samples() {
            if let Some(stop) = check_pre_sample_budgets(config, token_recorder, run_budget, start)
                .map(|reason| exhausted(reason, config))
                .or_else(|| check_judge_budgets(judge_budgets, &progress))
            {
                termination = stop;
                break;
            }

            apply_pacing(i, config);

            let tokens_before = token_recorder.total();
            let position = TrialPosition {
                trial: i,
                input_index: i % input_count,
            };
            let evaluation = match invoke_sample(
                &mut |input| sample(Some(position), input),
                &inputs[i as usize % inputs.len()],
            ) {
                Ok(evaluation) => evaluation,
                Err(abort) => {
                    return Err(progress.stopped(
                        config,
                        token_recorder,
                        run_budget,
                        start,
                        abort,
                        Some(position),
                    ));
                }
            };

            token_recorder.record(evaluation.service_tokens.total());
            record_post_trial_consumption(config, token_recorder, run_budget, tokens_before);
            progress.record(
                &evaluation,
                position,
                config.max_example_failures(),
                judge_budgets,
            );

            let remaining = config.samples() - (i + 1);
            if let Some(reason) = check_early_termination(&progress.aggregate, remaining, config) {
                termination = TerminationInfo::new(reason);
                break;
            }
        }

        let executed = progress.aggregate.total();
        Ok(progress.finish(
            config,
            token_recorder,
            run_budget,
            start,
            executed,
            termination,
        ))
    }
}

/// The trial a judge could not be used on: undecided, with the judge's
/// request undelivered.
fn unusable_judge(defect: &JudgeDefect) -> CriterionSampleResult {
    let check = JudgeCheck::new(
        defect.judge().to_owned(),
        defect.fingerprint().to_owned(),
        JudgeCheckOutcome::Undelivered(Undelivered::defective(defect.defect())),
        1,
    );
    CriterionSampleResult::of(defect.criterion().to_owned(), Vec::new(), vec![check])
}

/// What a run has counted so far.
#[derive(Default)]
struct RunProgress {
    indexed_failures: BTreeMap<(u32, String), u32>,
    judge_started: BTreeMap<String, Instant>,
    aggregate: SampleAggregate,
    criteria_counts: CriteriaCounts,
    service_tokens: TokenLedger,
    judge_tokens: TokenLedger,
    undelivered: BTreeMap<String, u32>,
}

impl RunProgress {
    fn record(
        &mut self,
        evaluation: &SampleEvaluation,
        position: TrialPosition,
        examples: u32,
        limits: &[JudgeLimit],
    ) {
        for record in evaluation
            .results
            .iter()
            .flat_map(CriterionSampleResult::judge_checks)
        {
            if let Some(start) = record.started {
                self.judge_started
                    .entry(record.judge().into())
                    .or_insert(start);
            }
        }
        for limit in limits.iter().filter(|limit| limit.charge > 0) {
            if evaluation
                .results
                .iter()
                .flat_map(CriterionSampleResult::judge_checks)
                .any(|row| row.judge() == limit.name && row.attempts() > 0)
            {
                self.judge_tokens
                    .record(&limit.name, crate::controls::Usage::unsplit(limit.charge));
            }
        }
        self.service_tokens.absorb(&evaluation.service_tokens);
        self.judge_tokens.absorb(&evaluation.judge_tokens);
        if let Some(failed) = &evaluation.undelivered {
            *self.undelivered.entry(failed.cause_label()).or_insert(0) += 1;
        }
        self.criteria_counts
            .record_sample(&evaluation.results, position);
        if let Some(failure) = evaluation
            .results
            .iter()
            .find_map(CriterionSampleResult::reason)
        {
            *self
                .indexed_failures
                .entry((
                    position.input_index,
                    crate::spec::keys::bounded_identity(failure.check()),
                ))
                .or_default() += 1;
        }
        record_contract_sample(&mut self.aggregate, evaluation, examples);
    }

    /// The run's result, `executed` samples having been begun.
    fn finish(
        self,
        config: &ExecutionConfig,
        token_recorder: &TokenRecorder,
        run_budget: Option<&RunBudget>,
        start: Instant,
        executed: u32,
        termination: TerminationInfo,
    ) -> ContractExecutionResult {
        let mut tokens = self.service_tokens.token_rows(TokenCallerKind::Service);
        tokens.extend(self.judge_tokens.token_rows(TokenCallerKind::Judge));
        let cost = build_cost_summary(
            start.elapsed(),
            token_recorder.total(),
            executed,
            run_budget,
        )
        .with_tokens(tokens);
        let summary = ExecutionSummary::new(
            config.samples(),
            executed,
            self.aggregate.successes(),
            self.aggregate.failures(),
            termination,
            cost,
        );
        let mut ledger = self.service_tokens;
        ledger.absorb(&self.judge_tokens);
        ContractExecutionResult {
            inputs: vec![],
            indexed_failures: self.indexed_failures,
            aggregate: self.aggregate,
            criteria_counts: self.criteria_counts,
            summary,
            token_recorder: token_recorder.clone(),
            ledger,
            undelivered: self.undelivered,
        }
    }

    /// The run stopped by `abort`, on counted trial `trial` or, with none,
    /// during warmup. The sample it stopped on was begun, so it is counted
    /// as executed, as neither a success nor a failure. A judge's defect
    /// leaves that trial undecided on the criterion it was asked for, which
    /// records the request among the judge's errors.
    fn stopped(
        mut self,
        config: &ExecutionConfig,
        token_recorder: &TokenRecorder,
        run_budget: Option<&RunBudget>,
        start: Instant,
        abort: SampleAbort,
        trial: Option<TrialPosition>,
    ) -> StoppedRun {
        let termination =
            match &abort {
                // A service's defect leaves no record, so its reason is never
                // read: the run's caller reports the defect itself.
                SampleAbort::Service(defect) => TerminationInfo::new(TerminationReason::Completed)
                    .with_detail(defect.to_string()),
                SampleAbort::Judge(defect) => TerminationInfo::new(TerminationReason::JudgeDefect)
                    .with_detail(defect.to_string()),
            };
        let executed = self.aggregate.total() + u32::from(trial.is_some());
        if let (SampleAbort::Judge(defect), Some(position)) = (&abort, trial) {
            self.criteria_counts
                .record_sample(&[unusable_judge(defect)], position);
        }
        let so_far = self.finish(
            config,
            token_recorder,
            run_budget,
            start,
            executed,
            termination,
        );
        StoppedRun {
            abort,
            so_far: Box::new(so_far),
        }
    }
}

/// The termination of a run the service's own budget, or a run-scoped one,
/// ended. Only the service's own states the behaviour it was answered with.
const fn exhausted(reason: TerminationReason, config: &ExecutionConfig) -> TerminationInfo {
    let own = matches!(
        reason,
        TerminationReason::TimeBudgetExhausted | TerminationReason::TokenBudgetExhausted
    );
    let termination = TerminationInfo::new(reason);
    if own {
        termination.with_exhaustion_behavior(config.on_budget_exhausted())
    } else {
        termination
    }
}

/// Decides whether the upcoming sample must be skipped because a judge's
/// token budget is exhausted: the first judge, in declaration order, whose
/// spend has reached its budget is named as the budget's owner.
fn check_judge_budgets(limits: &[JudgeLimit], progress: &RunProgress) -> Option<TerminationInfo> {
    limits.iter().find_map(|limit| {
        let spent = progress.judge_tokens.total_for(&limit.name);
        let elapsed = progress
            .judge_started
            .get(&limit.name)
            .map(Instant::elapsed)
            .unwrap_or_default();
        let (reason, detail) = if let Some(tokens) = limit
            .tokens
            .filter(|n| spent >= *n || spent.saturating_add(limit.charge) > *n)
        {
            (
                TerminationReason::TokenBudgetExhausted,
                format!(
                    "judge '{}': {spent} tokens consumed of a budget of {tokens}",
                    limit.name
                ),
            )
        } else {
            let time = limit.time.filter(|t| elapsed >= *t)?;
            (
                TerminationReason::TimeBudgetExhausted,
                format!(
                    "judge '{}': {elapsed:?} consumed of a budget of {time:?}",
                    limit.name
                ),
            )
        };
        let mut stop = TerminationInfo::new(reason)
            .with_budget_owner(&limit.name)
            .with_detail(detail);
        if limit.partial {
            stop = stop
                .with_exhaustion_behavior(crate::model::BudgetExhaustedBehavior::EvaluatePartial);
        }
        Some(stop)
    })
}

/// Invokes the sample closure once, converting a caught panic into a
/// [`Defect`] so a panicking service invocation aborts the run cleanly rather
/// than unwinding through the engine.
fn invoke_sample<I, F>(sample: &mut F, input: &I) -> Result<SampleEvaluation, SampleAbort>
where
    F: FnMut(&I) -> Result<SampleEvaluation, SampleAbort>,
{
    match catch_unwind(AssertUnwindSafe(|| sample(input))) {
        Ok(result) => result,
        Err(panic) => Err(SampleAbort::Service(Defect::new(panic_message(
            panic.as_ref(),
        )))),
    }
}

/// Extracts a human-readable message from a caught panic payload.
fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    panic.downcast_ref::<&str>().map_or_else(
        || {
            panic
                .downcast_ref::<String>()
                .map_or_else(|| "service invocation panicked".to_string(), Clone::clone)
        },
        |s| (*s).to_string(),
    )
}

/// Records one contract sample into the composite aggregate. The sample is a
/// failure if any criterion failed, the first failing criterion's violation
/// recorded as the representative failure; otherwise undecided if any
/// criterion is; otherwise a success.
fn record_contract_sample(
    aggregate: &mut SampleAggregate,
    evaluation: &SampleEvaluation,
    max_example_failures: u32,
) {
    let first_failure = evaluation
        .results
        .iter()
        .find_map(CriterionSampleResult::reason);
    match first_failure {
        Some(violation) => {
            aggregate.record_failure(violation, evaluation.elapsed, max_example_failures);
        }
        None if evaluation
            .results
            .iter()
            .any(CriterionSampleResult::undecided) =>
        {
            aggregate.record_undecided(evaluation.elapsed);
        }
        None => aggregate.record_success(evaluation.elapsed),
    }
}

/// Decides whether the upcoming sample must be skipped because a budget
/// is already exhausted.
///
/// Run-scoped budgets are checked before method-level ones: when both
/// scopes exhaust at the same sample, the more general cause is
/// reported. `method_start` is the wall-clock start of the per-method run.
///
/// The static charge for the upcoming sample is not yet in
/// `token_recorder` — it is recorded post-trial — so both the run-scoped
/// and method-level token checks project exactly **one** upcoming charge
/// on top of what is already recorded. Charges for prior samples are
/// already in `token_recorder.total()` and must not be re-projected.
fn check_pre_sample_budgets(
    config: &ExecutionConfig,
    token_recorder: &TokenRecorder,
    run_budget: Option<&RunBudget>,
    method_start: Instant,
) -> Option<TerminationReason> {
    let projected_charge = config.static_token_charge().unwrap_or(0);

    if let Some(rb) = run_budget {
        if rb.time_exhausted() {
            return Some(TerminationReason::RunTimeBudgetExhausted);
        }
        if rb.token_exhausted_at(projected_charge) {
            return Some(TerminationReason::RunTokenBudgetExhausted);
        }
    }

    if let Some(budget) = config.time_budget() {
        if method_start.elapsed() >= budget {
            return Some(TerminationReason::TimeBudgetExhausted);
        }
    }

    if let Some(budget) = config.token_budget() {
        if token_recorder.total() + projected_charge >= budget {
            return Some(TerminationReason::TokenBudgetExhausted);
        }
    }

    None
}

/// Sleeps for the configured pacing delay, if any.
///
/// Skips the delay entirely before the first sample — pacing is
/// about the interval *between* sample starts, so nothing precedes
/// sample zero.
fn apply_pacing(sample_index: u32, config: &ExecutionConfig) {
    if sample_index == 0 {
        return;
    }
    if let Some(pacing) = config.pacing_config() {
        let delay_ms = pacing.effective_delay_ms();
        if delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(delay_ms));
        }
    }
}

/// Records the token consumption attributable to a just-completed
/// trial.
///
/// Adds the configured static charge to the method-level
/// [`TokenRecorder`], then mirrors the resulting total delta (static
/// plus any dynamic charges the trial recorded itself) into the
/// run-scoped budget when one is active.
fn record_post_trial_consumption(
    config: &ExecutionConfig,
    token_recorder: &TokenRecorder,
    run_budget: Option<&RunBudget>,
    tokens_before_trial: u64,
) {
    if let Some(charge) = config.static_token_charge() {
        token_recorder.record(charge);
    }
    if let Some(rb) = run_budget {
        let delta = token_recorder.total().saturating_sub(tokens_before_trial);
        rb.record_tokens(delta);
    }
}

/// Builds the cost summary for a completed run, attaching the
/// run-scoped snapshot when a shared budget participated.
fn build_cost_summary(
    total_elapsed: Duration,
    total_tokens: u64,
    samples_executed: u32,
    run_budget: Option<&RunBudget>,
) -> CostSummary {
    run_budget.map_or_else(
        || CostSummary::new(total_elapsed, total_tokens, samples_executed),
        |rb| {
            CostSummary::new(total_elapsed, total_tokens, samples_executed)
                .with_run_scoped(rb.snapshot())
        },
    )
}

/// Checks whether early termination is warranted.
///
/// Returns `Some(reason)` when the engine can stop before running all
/// planned samples:
///
/// - `FailureInevitable` — the threshold is mathematically unreachable
///   given the failures already recorded, even with every undecided trial
///   counted as a pass.
/// - `SuccessGuaranteed` — the threshold is already met and will remain
///   met even if every remaining sample fails and every undecided trial is
///   counted as a failure, subject to the
///   `min_samples_for_validity` floor so early success does not bypass
///   the sample count required for a statistically valid verdict.
///
/// Returns `None` when execution should continue, including when no
/// success bar is configured (measure/explore/optimize callers).
// mavai-ref: JVI-BQTS77W — do not remove (resolves in mavai-orchestrator)
// mavai-ref: JVI-GZFMZXV — do not remove (resolves in mavai-orchestrator)
fn check_early_termination(
    aggregate: &SampleAggregate,
    remaining: u32,
    config: &ExecutionConfig,
) -> Option<TerminationReason> {
    let required = config.configured_required_successes()?;
    let successes = aggregate.successes();
    let executed = aggregate.total();

    // Failure-inevitable: can the threshold still be reached, with the
    // undecided trials counted as passes? Both counts must agree before the
    // run stops early.
    if successes + aggregate.undecided() + remaining < required {
        return Some(TerminationReason::FailureInevitable);
    }

    // Success-guaranteed: already guaranteed with the undecided trials
    // counted as failures, and enough samples for statistical validity, and
    // there are still planned samples to skip.
    if remaining > 0 && successes >= required {
        let floor = config.configured_min_samples_for_validity().unwrap_or(0);
        if executed >= floor {
            return Some(TerminationReason::SuccessGuaranteed);
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ContractViolation;

    // --- contract-driven path (run_contract) ---

    fn eval(results: Vec<CriterionSampleResult>) -> SampleEvaluation {
        SampleEvaluation::new(results, Duration::from_millis(1))
    }

    #[test]
    fn run_contract_accumulates_per_criterion_and_composite() {
        let config = ExecutionConfig::new(4);
        let recorder = TokenRecorder::new();
        let inputs = vec!["x".to_string()];

        // "a" always passes; "b" fails on even samples. Composite succeeds only
        // when both pass.
        let mut i = 0u32;
        let result =
            ExecutionEngine::run_contract(&config, &inputs, &recorder, None, &[], |_: &String| {
                let b_passes = i % 2 == 1;
                i += 1;
                Ok(eval(vec![
                    CriterionSampleResult::pass("a"),
                    if b_passes {
                        CriterionSampleResult::pass("b")
                    } else {
                        CriterionSampleResult::fail("b", ContractViolation::new("flake", "even"))
                    },
                ]))
            })
            .expect("no defect");

        let counts = result.criteria_counts();
        assert_eq!(counts.get("a").unwrap().pass(), 4);
        assert_eq!(counts.get("b").unwrap().pass(), 2);
        assert_eq!(counts.get("b").unwrap().fail(), 2);
        // Composite success requires every criterion to pass.
        assert_eq!(result.summary().successes(), 2);
        assert_eq!(result.summary().failures(), 2);
    }

    #[test]
    fn run_contract_aborts_on_defect() {
        let config = ExecutionConfig::new(10);
        let recorder = TokenRecorder::new();
        let inputs = vec!["x".to_string()];

        let mut i = 0u32;
        let result =
            ExecutionEngine::run_contract(&config, &inputs, &recorder, None, &[], |_: &String| {
                i += 1;
                if i == 3 {
                    Err(Defect::new("connection refused").into())
                } else {
                    Ok(eval(vec![CriterionSampleResult::pass("a")]))
                }
            });

        assert_eq!(
            result.unwrap_err().abort(),
            &SampleAbort::Service(Defect::new("connection refused"))
        );
    }

    #[test]
    fn run_contract_converts_panic_to_defect() {
        let config = ExecutionConfig::new(10);
        let recorder = TokenRecorder::new();
        let inputs = vec!["x".to_string()];

        let result =
            ExecutionEngine::run_contract(&config, &inputs, &recorder, None, &[], |_: &String| {
                panic!("kaboom");
            });

        assert_eq!(
            result.unwrap_err().abort(),
            &SampleAbort::Service(Defect::new("kaboom"))
        );
    }

    // --- Shared sampling-loop behaviour driven through run_contract ---

    /// A sample that always passes its single criterion.
    #[allow(
        clippy::unnecessary_wraps,
        reason = "signature must match the sampler fn type run_contract expects"
    )]
    fn pass_sample(_: &String) -> Result<SampleEvaluation, SampleAbort> {
        Ok(eval(vec![CriterionSampleResult::pass("a")]))
    }

    /// A sample that always fails its single criterion (composite failure).
    #[allow(
        clippy::unnecessary_wraps,
        reason = "signature must match the sampler fn type run_contract expects"
    )]
    fn fail_sample(_: &String) -> Result<SampleEvaluation, SampleAbort> {
        Ok(eval(vec![CriterionSampleResult::fail(
            "a",
            ContractViolation::new("check", "forced"),
        )]))
    }

    fn summary_of(result: Result<ContractExecutionResult, StoppedRun>) -> ExecutionSummary {
        result.expect("no defect").summary().clone()
    }

    #[test]
    fn runs_all_samples_when_no_budget() {
        let config = ExecutionConfig::new(10);
        let recorder = TokenRecorder::new();
        let inputs = vec!["input".to_string()];

        let summary = summary_of(ExecutionEngine::run_contract(
            &config,
            &inputs,
            &recorder,
            None,
            &[],
            pass_sample,
        ));

        assert_eq!(summary.samples_executed(), 10);
        assert_eq!(summary.successes(), 10);
    }

    #[test]
    fn cycles_inputs_round_robin() {
        let config = ExecutionConfig::new(6);
        let recorder = TokenRecorder::new();
        let inputs = vec!["a".to_string(), "b".to_string(), "c".to_string()];

        let mut seen = Vec::new();
        let _ = ExecutionEngine::run_contract(
            &config,
            &inputs,
            &recorder,
            None,
            &[],
            |input: &String| {
                seen.push(input.clone());
                Ok(eval(vec![CriterionSampleResult::pass("a")]))
            },
        );

        assert_eq!(seen, vec!["a", "b", "c", "a", "b", "c"]);
    }

    #[test]
    fn warmup_invocations_are_discarded() {
        let config = ExecutionConfig::new(3).with_warmup(2);
        let recorder = TokenRecorder::new();
        let inputs = vec!["input".to_string()];

        let mut total_calls = 0u32;
        let summary = summary_of(ExecutionEngine::run_contract(
            &config,
            &inputs,
            &recorder,
            None,
            &[],
            |_: &String| {
                total_calls += 1;
                Ok(eval(vec![CriterionSampleResult::pass("a")]))
            },
        ));

        assert_eq!(total_calls, 5); // 2 warmup + 3 samples
        assert_eq!(summary.samples_executed(), 3);
    }

    #[test]
    fn records_static_token_charges() {
        let config = ExecutionConfig::new(5).with_static_token_charge(100);
        let recorder = TokenRecorder::new();
        let inputs = vec!["input".to_string()];

        let _ = ExecutionEngine::run_contract(&config, &inputs, &recorder, None, &[], pass_sample);

        assert_eq!(recorder.total(), 500);
    }

    #[test]
    fn failure_inevitable_terminates_after_required_failures() {
        // 100 samples at 0.95 → require 95 successes; best possible after
        // 6 failures is 94/100 → FailureInevitable triggers on sample 6.
        let config = ExecutionConfig::new(100).min_pass_rate(0.95);
        let recorder = TokenRecorder::new();
        let inputs = vec!["input".to_string()];

        let summary = summary_of(ExecutionEngine::run_contract(
            &config,
            &inputs,
            &recorder,
            None,
            &[],
            fail_sample,
        ));

        assert_eq!(summary.samples_executed(), 6);
        assert_eq!(
            summary.termination().reason(),
            &TerminationReason::FailureInevitable
        );
    }

    #[test]
    fn success_guaranteed_terminates_when_threshold_met_and_floor_cleared() {
        // 100 samples at 0.90, no validity floor → require 90 successes.
        let config = ExecutionConfig::new(100).min_pass_rate(0.90);
        let recorder = TokenRecorder::new();
        let inputs = vec!["input".to_string()];

        let summary = summary_of(ExecutionEngine::run_contract(
            &config,
            &inputs,
            &recorder,
            None,
            &[],
            pass_sample,
        ));

        assert_eq!(summary.samples_executed(), 90);
        assert_eq!(
            summary.termination().reason(),
            &TerminationReason::SuccessGuaranteed
        );
    }

    #[test]
    fn a_required_count_ends_the_run_once_settled_either_way() {
        // A rule requiring 97 of 100: the 97th success guarantees it, the
        // fourth failure makes it unreachable.
        let config = ExecutionConfig::new(100).required_successes(97);
        let recorder = TokenRecorder::new();
        let inputs = vec!["input".to_string()];
        let passing = summary_of(ExecutionEngine::run_contract(
            &config,
            &inputs,
            &recorder,
            None,
            &[],
            pass_sample,
        ));
        assert_eq!(passing.samples_executed(), 97);
        assert_eq!(
            passing.termination().reason(),
            &TerminationReason::SuccessGuaranteed
        );
        let failing = summary_of(ExecutionEngine::run_contract(
            &config,
            &inputs,
            &recorder,
            None,
            &[],
            fail_sample,
        ));
        assert_eq!(failing.samples_executed(), 4);
        assert_eq!(
            failing.termination().reason(),
            &TerminationReason::FailureInevitable
        );
    }

    #[test]
    fn validity_floor_delays_success_guaranteed() {
        let config = ExecutionConfig::new(100)
            .min_pass_rate(0.90)
            .min_samples_for_validity(95);
        let recorder = TokenRecorder::new();
        let inputs = vec!["input".to_string()];

        let summary = summary_of(ExecutionEngine::run_contract(
            &config,
            &inputs,
            &recorder,
            None,
            &[],
            pass_sample,
        ));

        assert_eq!(summary.samples_executed(), 95);
        assert_eq!(
            summary.termination().reason(),
            &TerminationReason::SuccessGuaranteed
        );
    }

    #[test]
    fn without_min_pass_rate_runs_to_completion_even_on_all_failures() {
        // Measure / explore / optimize callers never set min_pass_rate;
        // they must always run every planned sample.
        let config = ExecutionConfig::new(50);
        let recorder = TokenRecorder::new();
        let inputs = vec!["input".to_string()];

        let summary = summary_of(ExecutionEngine::run_contract(
            &config,
            &inputs,
            &recorder,
            None,
            &[],
            fail_sample,
        ));

        assert_eq!(summary.samples_executed(), 50);
        assert_eq!(
            summary.termination().reason(),
            &TerminationReason::Completed
        );
    }

    #[test]
    fn token_budget_terminates_early() {
        let config = ExecutionConfig::new(100)
            .with_static_token_charge(100)
            .with_token_budget(250);
        let recorder = TokenRecorder::new();
        let inputs = vec!["input".to_string()];

        let summary = summary_of(ExecutionEngine::run_contract(
            &config,
            &inputs,
            &recorder,
            None,
            &[],
            pass_sample,
        ));

        assert!(summary.samples_executed() < 100);
        assert_eq!(
            summary.termination().reason(),
            &TerminationReason::TokenBudgetExhausted
        );
    }

    #[test]
    fn run_scoped_token_budget_terminates_sample_loop() {
        let config = ExecutionConfig::new(100).with_static_token_charge(50);
        let recorder = TokenRecorder::new();
        let inputs = vec!["input".to_string()];
        let run_budget = RunBudget::new(None, Some(150));

        let summary = summary_of(ExecutionEngine::run_contract(
            &config,
            &inputs,
            &recorder,
            Some(&run_budget),
            &[],
            pass_sample,
        ));

        assert!(summary.samples_executed() < 100);
        assert_eq!(
            summary.termination().reason(),
            &TerminationReason::RunTokenBudgetExhausted
        );
        assert!(summary.cost().run_scoped().is_some());
    }

    #[test]
    fn pacing_delay_applies_between_samples() {
        use crate::controls::PacingConfig;
        // 4 samples at 50ms pacing = 3 inter-sample delays = ≥150ms total.
        let config = ExecutionConfig::new(4).pacing(PacingConfig::new().min_ms_per_sample(50));
        let recorder = TokenRecorder::new();
        let inputs = vec!["input".to_string()];

        let start = Instant::now();
        let _ = ExecutionEngine::run_contract(&config, &inputs, &recorder, None, &[], pass_sample);
        let elapsed = start.elapsed();

        assert!(
            elapsed >= Duration::from_millis(150),
            "expected ≥ (samples-1)*50ms, got {elapsed:?}"
        );
    }

    #[test]
    #[should_panic(expected = "inputs must not be empty")]
    fn panics_on_empty_inputs() {
        let config = ExecutionConfig::new(10);
        let recorder = TokenRecorder::new();
        let _ = ExecutionEngine::run_contract(&config, &[], &recorder, None, &[], pass_sample);
    }

    // --- Isolated coverage for the private sampling-loop helpers ---

    mod check_pre_sample_budgets {
        use super::*;

        #[test]
        fn returns_none_when_no_budgets_configured() {
            let config = ExecutionConfig::new(10);
            let recorder = TokenRecorder::new();
            let start = Instant::now();

            assert!(check_pre_sample_budgets(&config, &recorder, None, start).is_none());
        }

        #[test]
        fn prefers_run_scoped_time_over_method_level() {
            // Both scopes are about to exhaust; the run-scoped cause
            // must win because it is the broader constraint.
            let config = ExecutionConfig::new(10).with_time_budget(Duration::from_millis(1));
            let recorder = TokenRecorder::new();
            let run_budget = RunBudget::new(Some(Duration::from_millis(1)), None);
            std::thread::sleep(Duration::from_millis(5));
            let start = Instant::now()
                .checked_sub(Duration::from_millis(10))
                .unwrap();

            let reason = check_pre_sample_budgets(&config, &recorder, Some(&run_budget), start);
            assert_eq!(reason, Some(TerminationReason::RunTimeBudgetExhausted));
        }

        #[test]
        fn prefers_run_scoped_tokens_over_method_level() {
            let config = ExecutionConfig::new(10)
                .with_static_token_charge(50)
                .with_token_budget(50);
            let recorder = TokenRecorder::new();
            let run_budget = RunBudget::new(None, Some(10));

            let reason =
                check_pre_sample_budgets(&config, &recorder, Some(&run_budget), Instant::now());
            assert_eq!(reason, Some(TerminationReason::RunTokenBudgetExhausted));
        }

        #[test]
        fn reports_method_level_time_when_run_scoped_clear() {
            let config = ExecutionConfig::new(10).with_time_budget(Duration::from_millis(1));
            let recorder = TokenRecorder::new();
            let start = Instant::now()
                .checked_sub(Duration::from_millis(10))
                .unwrap();

            let reason = check_pre_sample_budgets(&config, &recorder, None, start);
            assert_eq!(reason, Some(TerminationReason::TimeBudgetExhausted));
        }

        #[test]
        fn reports_method_level_tokens_when_consumed_exceeds_budget() {
            let config = ExecutionConfig::new(10).with_token_budget(100);
            let recorder = TokenRecorder::new();
            recorder.record(100);

            let reason = check_pre_sample_budgets(&config, &recorder, None, Instant::now());
            assert_eq!(reason, Some(TerminationReason::TokenBudgetExhausted));
        }

        #[test]
        fn projects_only_the_upcoming_static_charge_not_all_prior() {
            // Three prior samples already recorded (3 × 100). The check
            // for the fourth must project exactly one upcoming charge —
            // 300 + 100 = 400, below the 450 budget — so it proceeds. The
            // earlier defect projected one charge *per elapsed sample*
            // (300 + 4 × 100 = 700), which would have terminated here.
            let config = ExecutionConfig::new(10)
                .with_static_token_charge(100)
                .with_token_budget(450);
            let recorder = TokenRecorder::new();
            recorder.record(300);

            let reason = check_pre_sample_budgets(&config, &recorder, None, Instant::now());
            assert_eq!(reason, None);
        }

        #[test]
        fn terminates_when_recorded_plus_one_upcoming_charge_meets_budget() {
            // 400 recorded + one projected 100 = 500 ≥ 500 budget → stop.
            let config = ExecutionConfig::new(10)
                .with_static_token_charge(100)
                .with_token_budget(500);
            let recorder = TokenRecorder::new();
            recorder.record(400);

            let reason = check_pre_sample_budgets(&config, &recorder, None, Instant::now());
            assert_eq!(reason, Some(TerminationReason::TokenBudgetExhausted));
        }
    }

    mod record_post_trial_consumption {
        use super::*;

        #[test]
        fn records_static_charge_when_configured() {
            let config = ExecutionConfig::new(1).with_static_token_charge(75);
            let recorder = TokenRecorder::new();

            record_post_trial_consumption(&config, &recorder, None, 0);

            assert_eq!(recorder.total(), 75);
        }

        #[test]
        fn no_op_on_recorder_when_no_static_charge() {
            let config = ExecutionConfig::new(1);
            let recorder = TokenRecorder::new();
            recorder.record(20); // dynamic charge already recorded by the trial

            record_post_trial_consumption(&config, &recorder, None, 0);

            assert_eq!(recorder.total(), 20);
        }

        #[test]
        fn mirrors_total_delta_into_run_budget() {
            let config = ExecutionConfig::new(1).with_static_token_charge(30);
            let recorder = TokenRecorder::new();
            // Simulate a trial that recorded 10 dynamic tokens itself.
            recorder.record(10);
            let tokens_before = 0; // snapshot captured before the trial ran
            let run_budget = RunBudget::new(None, Some(1_000));

            record_post_trial_consumption(&config, &recorder, Some(&run_budget), tokens_before);

            // 10 dynamic + 30 static = 40 mirrored into the run-scoped budget.
            assert_eq!(run_budget.tokens_consumed(), 40);
        }

        #[test]
        fn saturating_delta_protects_against_non_monotonic_recorder() {
            // Defensive: tokens_before_trial greater than current total
            // (a clone/reset path) must not panic or underflow.
            let config = ExecutionConfig::new(1);
            let recorder = TokenRecorder::new();
            let run_budget = RunBudget::new(None, Some(1_000));

            record_post_trial_consumption(&config, &recorder, Some(&run_budget), 500);

            assert_eq!(run_budget.tokens_consumed(), 0);
        }
    }

    mod build_cost_summary {
        use super::*;

        #[test]
        fn omits_run_scoped_snapshot_without_budget() {
            let cost = build_cost_summary(Duration::from_millis(100), 500, 10, None);

            assert!(cost.run_scoped().is_none());
        }

        #[test]
        fn attaches_snapshot_when_run_budget_present() {
            let run_budget = RunBudget::new(None, Some(1_000));
            run_budget.record_tokens(250);

            let cost = build_cost_summary(Duration::from_millis(100), 500, 10, Some(&run_budget));

            let snapshot = cost.run_scoped().expect("snapshot expected");
            assert_eq!(snapshot.tokens_consumed(), 250);
            assert_eq!(snapshot.token_budget(), Some(1_000));
        }
    }

    // --- judged samples ---

    use std::sync::Arc;
    use std::thread;

    use crate::controls::Usage;
    use crate::criteria::{Criterion, JudgeCheck, JudgeCheckOutcome};
    use crate::judging::{Judge, JudgeFailure, JudgeRequest, Judged, Judgement};
    use crate::model::DeliveryCause;

    /// A sample a judge left undecided.
    #[allow(
        clippy::unnecessary_wraps,
        reason = "signature must match the sampler fn type run_contract expects"
    )]
    fn undecided_sample(_: &String) -> Result<SampleEvaluation, SampleAbort> {
        let check = JudgeCheck::new(
            "judge".to_owned(),
            "fingerprint".to_owned(),
            JudgeCheckOutcome::Undelivered(Undelivered::delivery(
                DeliveryCause::ServerError,
                "busy",
            )),
            1,
        );
        Ok(eval(vec![CriterionSampleResult::of(
            "a".to_owned(),
            Vec::new(),
            vec![check],
        )]))
    }

    #[test]
    fn undecided_samples_are_neither_successes_nor_failures() {
        let config = ExecutionConfig::new(4);
        let recorder = TokenRecorder::new();
        let inputs = vec!["input".to_string()];
        let result =
            ExecutionEngine::run_contract(&config, &inputs, &recorder, None, &[], undecided_sample)
                .expect("no abort");
        assert_eq!(result.aggregate().undecided(), 4);
        assert_eq!(result.summary().samples_executed(), 4);
        assert_eq!(result.summary().successes(), 0);
        assert_eq!(result.summary().failures(), 0);
    }

    #[test]
    fn failure_is_inevitable_only_with_undecided_samples_counted_as_passes() {
        // 10 samples at 0.5 require 5 successes. Counted as fails, six
        // undecided samples would make failure inevitable; counted as
        // passes, nothing can, so the run goes on to the end.
        let config = ExecutionConfig::new(10).min_pass_rate(0.5);
        let recorder = TokenRecorder::new();
        let inputs = vec!["input".to_string()];
        let summary = summary_of(ExecutionEngine::run_contract(
            &config,
            &inputs,
            &recorder,
            None,
            &[],
            undecided_sample,
        ));
        assert_eq!(summary.samples_executed(), 10);
        assert_eq!(
            summary.termination().reason(),
            &TerminationReason::Completed
        );
    }

    /// A judge that takes its time and spends tokens of its own.
    struct SlowJudge {
        pause: Duration,
        budget: Option<u64>,
    }

    impl Judge for SlowJudge {
        fn name(&self) -> &'static str {
            "slow"
        }

        fn fingerprint(&self) -> &'static str {
            "slow-1"
        }

        fn token_budget(&self) -> Option<u64> {
            self.budget
        }

        fn judge(
            &self,
            _request: &JudgeRequest,
            tokens: &mut TokenLedger,
        ) -> Result<Judged, JudgeFailure> {
            thread::sleep(self.pause);
            tokens.record("slow", Usage::of("anthropic", "haiku", 8, 2));
            Ok(Judgement::pass().into())
        }
    }

    /// A service that answers at once and spends tokens.
    struct Echo {
        judge: Arc<dyn Judge>,
    }

    impl ServiceContract for Echo {
        type Input = String;
        type Output = String;

        fn id(&self) -> &'static str {
            "echo"
        }

        fn invoke(&self, input: &String, cost: &mut Cost) -> Result<String, InvokeError> {
            cost.record(Usage::of("openai", "small", 3, 1));
            Ok(input.clone())
        }

        fn judged_input(&self, input: &String) -> Option<String> {
            Some(input.clone())
        }

        fn criteria(&self) -> Criteria<String> {
            Criteria::of([Criterion::meeting()
                .pass_rate(0.5)
                .name("judged")
                .judged_by(Arc::clone(&self.judge))
                .build()])
        }
    }

    #[test]
    fn a_judge_s_time_is_outside_the_service_s_recorded_duration() {
        let pause = Duration::from_millis(50);
        let contract = Echo {
            judge: Arc::new(SlowJudge {
                pause,
                budget: None,
            }),
        };
        let started = Instant::now();
        let evaluation =
            sample_contract(&contract, &contract.criteria(), &"q".to_owned()).expect("no abort");
        assert!(started.elapsed() >= pause, "the judge was asked");
        assert!(
            evaluation.elapsed < pause,
            "the service's duration {:?} includes the judge's {pause:?}",
            evaluation.elapsed
        );
    }

    #[test]
    fn the_service_s_tokens_and_the_judge_s_are_kept_apart() {
        let contract = Echo {
            judge: Arc::new(SlowJudge {
                pause: Duration::ZERO,
                budget: None,
            }),
        };
        let criteria = contract.criteria();
        let recorder = TokenRecorder::new();
        let inputs = vec!["q".to_owned()];
        let result = ExecutionEngine::run_contract(
            &ExecutionConfig::new(3),
            &inputs,
            &recorder,
            None,
            &judge_budgets(&criteria),
            |input: &String| sample_contract(&contract, &criteria, input),
        )
        .expect("no abort");
        // The service's account, and its budget, never see the judge.
        assert_eq!(recorder.total(), 12);
        assert_eq!(result.summary().cost().total_tokens(), 12);
        assert_eq!(result.ledger().total_for("echo"), 12);
        assert_eq!(result.ledger().total_for("slow"), 30);
        assert_eq!(result.ledger().rows().len(), 2);
    }

    #[test]
    fn a_judge_whose_budget_is_spent_stops_the_run_and_is_named() {
        let contract = Echo {
            judge: Arc::new(SlowJudge {
                pause: Duration::ZERO,
                budget: Some(25),
            }),
        };
        let criteria = contract.criteria();
        let inputs = vec!["q".to_owned()];
        let result = ExecutionEngine::run_contract(
            &ExecutionConfig::new(10).with_token_budget(1_000),
            &inputs,
            &TokenRecorder::new(),
            None,
            &judge_budgets(&criteria),
            |input: &String| sample_contract(&contract, &criteria, input),
        )
        .expect("no abort");
        // 10 judge tokens a sample: 30 spent after three, which reaches 25.
        let termination = result.summary().termination();
        assert_eq!(result.summary().samples_executed(), 3);
        assert_eq!(
            termination.reason(),
            &TerminationReason::TokenBudgetExhausted
        );
        assert_eq!(termination.budget_owner(), Some("slow"));
    }
}
