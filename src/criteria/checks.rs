//! A criterion's checks and their evaluation on one sample.
//!
//! Every check is evaluated, in declaration order, and each failure is
//! recorded. A judge is the one check not evaluated once the trial has
//! definitely failed: it is counted skipped. A judge that gives no verdict
//! leaves the trial undecided and does not stop the checks after it.

use std::sync::Arc;

use crate::criteria::criterion::Reach;
use crate::criteria::judged::{InputCheck, JudgedPart};
use crate::criteria::result::{CriterionSampleResult, JudgeCheck, JudgeCheckOutcome};
use crate::judging::{Judge, JudgeDefect, JudgeFailure, JudgeRequest, Judgement, RubricUse};
use crate::model::{ContractViolation, Outcome};

type Plain<V> = Box<dyn Fn(&V) -> Outcome + Send + Sync>;

/// One check of a criterion over a value type `V`.
pub enum Check<V> {
    /// A named deterministic check on the value.
    Plain { name: String, check: Plain<V> },
    /// A named deterministic check on the input and the value.
    PerInput { name: String, check: InputCheck<V> },
    /// A judge asked about a part of the value.
    Judged(JudgedPart<V>),
}

impl<V> Check<V> {
    pub(crate) fn plain(
        name: impl Into<String>,
        check: impl Fn(&V) -> Outcome + Send + Sync + 'static,
    ) -> Self {
        Self::Plain {
            name: name.into(),
            check: Box::new(check),
        }
    }

    /// The check's name: a judged check is named by its judge.
    pub(crate) fn name(&self) -> String {
        match self {
            Self::Plain { name, .. } | Self::PerInput { name, .. } => name.clone(),
            Self::Judged(part) => part.judge.name().to_owned(),
        }
    }

    pub(crate) fn judge(&self) -> Option<&Arc<dyn Judge>> {
        match self {
            Self::Judged(part) => Some(&part.judge),
            _ => None,
        }
    }

    pub(crate) const fn reads_input(&self) -> bool {
        !matches!(self, Self::Plain { .. })
    }
}

/// What a criterion's checks have found on one sample so far.
#[derive(Default)]
pub struct Tally {
    check_states: Vec<(String, super::evidence::CheckState)>,
    pub(super) failed_transform: bool,
    violations: Vec<ContractViolation>,
    judge_checks: Vec<JudgeCheck>,
}

impl Tally {
    pub(super) fn has_violations(&self) -> bool {
        !self.violations.is_empty()
    }
    pub(crate) fn violate(&mut self, violation: ContractViolation) {
        self.violations.push(violation);
    }

    pub(crate) fn into_result(self, criterion: &str) -> CriterionSampleResult {
        let mut result =
            CriterionSampleResult::of(criterion.to_owned(), self.violations, self.judge_checks);
        result.check_states = self.check_states;
        result.failed_transform = self.failed_transform;
        result
    }
}

/// Evaluates every check on `value`, in order, into `tally`.
///
/// # Errors
///
/// The [`JudgeDefect`] of a judge that cannot be used: the run stops.
pub fn run_checks<V>(
    criterion: &str,
    checks: &[Check<V>],
    value: &V,
    reach: &mut Reach<'_>,
    tally: &mut Tally,
) -> Result<(), JudgeDefect> {
    for check in checks {
        match check {
            Check::Plain { name, check } => {
                let outcome = check(value);
                tally.check_states.push((
                    name.clone(),
                    if outcome.is_ok() {
                        super::evidence::CheckState::Passed
                    } else {
                        super::evidence::CheckState::Failed
                    },
                ));
                if let Err(violation) = outcome {
                    tally.violate(violation);
                }
            }
            Check::PerInput { name, check } => {
                let input = reach.input.unwrap_or_else(|| needs_input(criterion, name));
                let outcome = check.check(input, value);
                tally.check_states.push((
                    name.clone(),
                    if outcome.is_ok() {
                        super::evidence::CheckState::Passed
                    } else {
                        super::evidence::CheckState::Failed
                    },
                ));
                if let Err(violation) = outcome {
                    tally.violate(violation);
                }
            }
            Check::Judged(part) => ask(criterion, part, value, reach, tally)?,
        }
    }
    Ok(())
}

/// Counts every judge among `checks` skipped: the value they would have
/// judged was never made.
pub fn skip_judges<V>(checks: &[Check<V>], tally: &mut Tally) {
    for check in checks.iter().filter(|check| check.judge().is_none()) {
        tally
            .check_states
            .push((check.name(), super::evidence::CheckState::Skipped));
    }
    for judge in checks.iter().filter_map(Check::judge) {
        tally.judge_checks.push(skipped(judge.as_ref()));
    }
}

fn ask<V>(
    criterion: &str,
    part: &JudgedPart<V>,
    value: &V,
    reach: &mut Reach<'_>,
    tally: &mut Tally,
) -> Result<(), JudgeDefect> {
    let judge = part.judge.as_ref();
    if !tally.violations.is_empty() {
        tally.judge_checks.push(skipped(judge));
        return Ok(());
    }
    let input = reach
        .input
        .unwrap_or_else(|| needs_input(criterion, judge.name()));
    let rubric = if let Some(source) = &part.rubric {
        let Some(rubric) = source.rubric_for(input) else {
            tally.judge_checks.push(skipped(judge));
            return Ok(());
        };
        Some(rubric)
    } else {
        None
    };
    let Some(judged_input) = reach.judged_input else {
        panic!(
            "criterion '{criterion}' names judge '{}', but the contract does not say how its \
             input reads to a judge: implement ServiceContract::judged_input",
            judge.name()
        )
    };
    let mut request = JudgeRequest::new(judged_input, (part.response)(value));
    if let Some(rubric) = rubric {
        request = request.with_rubric(rubric);
    }
    let (outcome, attempts) = match judge.judge(&request, reach.tokens) {
        Ok(judged) => {
            let attempts = judged.attempts();
            let judgement = judged.into_judgement();
            if let Judgement::Fail { explanation } = &judgement {
                tally.violate(ContractViolation::new(judge.name(), explanation.clone()));
            }
            (JudgeCheckOutcome::Judged(judgement), attempts)
        }
        Err(JudgeFailure::Undelivered(undelivered)) => {
            let attempts = undelivered.attempts();
            (JudgeCheckOutcome::Undelivered(undelivered), attempts)
        }
        Err(JudgeFailure::Defect(defect)) => {
            return Err(JudgeDefect::new(criterion, judge, defect));
        }
    };
    tally.judge_checks.push(JudgeCheck::new(
        judge.name().to_owned(),
        judge.fingerprint().to_owned(),
        outcome,
        attempts,
    ));
    Ok(())
}

pub fn skipped(judge: &dyn Judge) -> JudgeCheck {
    JudgeCheck::new(
        judge.name().to_owned(),
        judge.fingerprint().to_owned(),
        JudgeCheckOutcome::Skipped,
        0,
    )
}

fn needs_input(criterion: &str, check: &str) -> ! {
    panic!(
        "criterion '{criterion}' has a check that reads the input ('{check}'): evaluate it on a \
         Sample (Criteria::evaluate_sample), which carries the input"
    )
}

/// Refuses a judge given a rubric its instruction does not read, or none
/// where it needs one.
///
/// # Panics
///
/// Panics, naming the judge and what is wrong, on either mismatch.
pub fn require_rubric_use<V>(checks: &[Check<V>]) {
    for check in checks {
        let Check::Judged(part) = check else { continue };
        let judge = part.judge.as_ref();
        let what = judge.stock_instruction().map_or_else(
            || "a request template".to_owned(),
            |stock| format!("the stock text {}", stock.identifier()),
        );
        match (judge.rubric_use(), part.rubric.is_some()) {
            (RubricUse::Required, false) => panic!(
                "judge '{}' uses {what}, which compares the response with a rubric.\nThis \
                 criterion gives it none. Use \
                 judged(Judging::by(judge).whole_response().rubric(self.rubric(..))).",
                judge.name()
            ),
            (RubricUse::None, true) => panic!(
                "judge '{}' uses {what}, which reads no rubric.\nThis criterion gives it one. \
                 Remove .rubric(..), or use a judge whose instruction reads it.",
                judge.name()
            ),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::controls::TokenLedger;
    use crate::criteria::{
        Criterion, CriterionOutcome, CriterionSampleResult, JudgeCheckOutcome, Judging,
        RubricSource, Sample,
    };
    use crate::judging::{
        DeliveryCause, Judge, JudgeFailure, JudgeRequest, Judged, Judgement, RubricUse,
        ScriptedJudge, StockInstruction, Undelivered, stock_instruction,
    };
    use crate::model::{ContractViolation, Defect, Outcome};

    fn fails(check: &'static str) -> impl Fn(&String) -> Outcome {
        move |_| Err(ContractViolation::new(check, "no"))
    }

    /// A scripted judge answering `judgement`, and the count of its calls.
    fn counted(name: &str, judgement: Judgement) -> (Arc<dyn Judge>, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&calls);
        let judge = ScriptedJudge::named(name).answering(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
            judgement.clone()
        });
        (judge, calls)
    }

    fn on(criterion: &Criterion<String>, input: &str, response: &str) -> CriterionSampleResult {
        let input = input.to_owned();
        let response = response.to_owned();
        let sample = Sample::new(&input, &response).judged_input(Some(input.clone()));
        criterion
            .evaluate_sample(&sample, &mut TokenLedger::new())
            .expect("no judge defect")
    }

    /// A judge that answers every request with a fixed failure.
    struct Failing(fn() -> JudgeFailure);

    impl Judge for Failing {
        fn name(&self) -> &'static str {
            "failing"
        }
        fn fingerprint(&self) -> &'static str {
            "000000000000"
        }
        fn judge(&self, _: &JudgeRequest, _: &mut TokenLedger) -> Result<Judged, JudgeFailure> {
            Err((self.0)())
        }
    }

    /// A judge on a stock instruction, which it never gets to use.
    struct OnStock(&'static str);

    impl Judge for OnStock {
        fn name(&self) -> &'static str {
            "stocked"
        }
        fn fingerprint(&self) -> &'static str {
            "000000000000"
        }
        fn rubric_use(&self) -> RubricUse {
            self.stock_instruction()
                .map_or(RubricUse::Unstated, StockInstruction::rubric_use)
        }
        fn stock_instruction(&self) -> Option<&'static StockInstruction> {
            stock_instruction(self.0)
        }
        fn judge(&self, _: &JudgeRequest, _: &mut TokenLedger) -> Result<Judged, JudgeFailure> {
            Ok(Judgement::pass().into())
        }
    }

    #[test]
    fn every_failing_check_is_recorded() {
        let criterion = Criterion::meeting()
            .pass_rate(0.9)
            .name("c")
            .satisfies("first", fails("first"))
            .satisfies("second", fails("second"))
            .build();
        let result = criterion.evaluate(&"r".to_owned(), None);
        let checks: Vec<&str> = result
            .violations()
            .iter()
            .map(ContractViolation::check)
            .collect();
        assert_eq!(checks, ["first", "second"]);
    }

    #[test]
    fn a_judge_reads_the_judged_input_and_the_response() {
        let judge = ScriptedJudge::named("echo").answering(|request: &JudgeRequest| {
            Judgement::fail(format!("{} / {}", request.input(), request.response()))
        });
        let criterion = Criterion::meeting()
            .pass_rate(0.9)
            .name("c")
            .judged_by(judge)
            .build();
        let result = on(&criterion, "question", "answer");
        assert_eq!(result.outcome(), CriterionOutcome::Fail);
        let violation = result.reason().unwrap();
        assert_eq!(
            (violation.check(), violation.reason()),
            ("echo", "question / answer")
        );
    }

    #[test]
    fn a_judge_is_not_asked_after_a_definite_failure() {
        let (judge, calls) = counted("j", Judgement::pass());
        let criterion = Criterion::meeting()
            .pass_rate(0.9)
            .name("c")
            .satisfies("first", fails("first"))
            .judged_by(judge)
            .build();
        let result = on(&criterion, "q", "r");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(result.outcome(), CriterionOutcome::Fail);
        assert_eq!(
            result.judge_checks()[0].outcome(),
            &JudgeCheckOutcome::Skipped
        );
        assert_eq!(result.judge_checks()[0].attempts(), 0);
    }

    #[test]
    fn an_undecided_judge_does_not_stop_the_checks_after_it() {
        let (unsure, _) = counted("unsure", Judgement::cannot_judge("ambiguous"));
        let (second, calls) = counted("second", Judgement::pass());
        let undecided = Criterion::meeting()
            .pass_rate(0.9)
            .name("c")
            .judged_by(unsure.clone())
            .judged_by(second)
            .build();
        assert_eq!(
            on(&undecided, "q", "r").outcome(),
            CriterionOutcome::Undecided
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let failed_after = Criterion::meeting()
            .pass_rate(0.9)
            .name("c")
            .judged_by(unsure)
            .satisfies("later", fails("later"))
            .build();
        assert_eq!(
            on(&failed_after, "q", "r").outcome(),
            CriterionOutcome::Fail
        );
    }

    #[test]
    fn an_undelivered_judgement_leaves_the_trial_undecided() {
        let judge = Arc::new(Failing(|| {
            JudgeFailure::Undelivered(
                Undelivered::delivery(DeliveryCause::RateLimited, "429").after_attempts(3),
            )
        }));
        let criterion = Criterion::meeting()
            .pass_rate(0.9)
            .name("c")
            .satisfies("holds", |_: &String| Ok(()))
            .judged_by(judge)
            .build();
        let result = on(&criterion, "q", "r");
        assert!(result.undecided());
        assert_eq!(result.judge_checks()[0].attempts(), 3);
    }

    #[test]
    fn a_judge_defect_stops_the_run() {
        let judge = Arc::new(Failing(|| {
            JudgeFailure::Defect(Defect::new("judge 'failing' was refused: 401"))
        }));
        let criterion = Criterion::meeting()
            .pass_rate(0.9)
            .name("c")
            .judged_by(judge)
            .build();
        let (input, response) = ("q".to_owned(), "r".to_owned());
        let sample = Sample::new(&input, &response).judged_input(Some(input.clone()));
        let defect = criterion
            .evaluate_sample(&sample, &mut TokenLedger::new())
            .unwrap_err();
        assert_eq!(defect.judge(), "failing");
        assert!(defect.to_string().contains("401"));
    }

    #[test]
    fn a_rubric_is_drawn_from_the_input_and_its_absence_skips_the_judge() {
        let (judge, calls) = counted("equivalent", Judgement::pass());
        let criterion =
            Criterion::meeting()
                .pass_rate(0.9)
                .name("c")
                .judged(Judging::by(judge).whole_response().rubric(RubricSource::of(
                    |q: &String| (q != "unreferenced").then(|| format!("reference for {q}")),
                )))
                .build();
        assert!(on(&criterion, "q", "r").passed());
        let skipped = on(&criterion, "unreferenced", "r");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(skipped.passed());
        assert_eq!(
            skipped.judge_checks()[0].outcome(),
            &JudgeCheckOutcome::Skipped
        );
    }

    #[test]
    fn a_judge_after_a_failed_transform_counts_skipped() {
        let (judge, calls) = counted("j", Judgement::pass());
        let criterion = Criterion::meeting()
            .pass_rate(0.9)
            .name("c")
            .transforming(|_: &String| -> Result<String, ContractViolation> {
                Err(ContractViolation::new("parse", "not JSON"))
            })
            .judged_by(judge)
            .build();
        let result = on(&criterion, "q", "r");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(result.reason().map(ContractViolation::check), Some("parse"));
        assert_eq!(
            result.judge_checks()[0].outcome(),
            &JudgeCheckOutcome::Skipped
        );
    }

    #[test]
    fn a_per_input_check_sees_the_input() {
        let criterion = Criterion::meeting()
            .pass_rate(0.9)
            .name("c")
            .satisfies_per_input(
                "mentions",
                crate::criteria::InputCheck::of(|q: &String, r: &String| {
                    if r.contains(q.as_str()) {
                        Ok(())
                    } else {
                        Err(ContractViolation::new("mentions", format!("no '{q}'")))
                    }
                }),
            )
            .build();
        assert!(on(&criterion, "limit", "the limit is 4 g").passed());
        assert!(!on(&criterion, "limit", "take two").passed());
    }

    #[test]
    #[should_panic(expected = "which compares the response with a rubric")]
    fn a_stock_text_that_needs_a_rubric_is_refused_without_one() {
        let _ = Criterion::<String>::meeting()
            .pass_rate(0.9)
            .name("c")
            .judged_by(Arc::new(OnStock("judge/equivalent@1")))
            .build();
    }

    #[test]
    #[should_panic(expected = "which reads no rubric")]
    fn a_stock_text_that_reads_no_rubric_is_refused_with_one() {
        let _ = Criterion::<String>::meeting()
            .pass_rate(0.9)
            .name("c")
            .judged(
                Judging::by(Arc::new(OnStock("judge/refused@1")))
                    .whole_response()
                    .rubric(RubricSource::of(|_: &String| None)),
            )
            .build();
    }

    #[test]
    #[should_panic(expected = "implement ServiceContract::judged_input")]
    fn a_judge_asked_without_the_judged_input_is_a_defect() {
        let criterion = Criterion::meeting()
            .pass_rate(0.9)
            .name("c")
            .judged_by(ScriptedJudge::named("j").answering(|_| Judgement::pass()))
            .build();
        let (input, response) = ("q".to_owned(), "r".to_owned());
        let _ = criterion.evaluate_sample(&Sample::new(&input, &response), &mut TokenLedger::new());
    }

    #[test]
    #[should_panic(expected = "evaluate it on a Sample")]
    fn a_criterion_that_reads_the_input_needs_a_sample() {
        let criterion = Criterion::meeting()
            .pass_rate(0.9)
            .name("c")
            .judged_by(ScriptedJudge::named("j").answering(|_| Judgement::pass()))
            .build();
        let _ = criterion.evaluate(&"r".to_owned(), None);
    }

    #[test]
    fn a_criterion_lists_its_judges_and_whether_it_reads_the_input() {
        let judge = ScriptedJudge::named("j").answering(|_| Judgement::pass());
        let judged = Criterion::<String>::meeting()
            .pass_rate(0.9)
            .name("c")
            .satisfies("holds", |_: &String| Ok(()))
            .judged_by(judge)
            .build();
        assert!(judged.reads_input());
        assert_eq!(judged.postconditions(), ["holds", "j"]);
        assert_eq!(judged.judges()[0].name(), "j");
        let plain = Criterion::<String>::meeting()
            .pass_rate(0.9)
            .name("p")
            .satisfies("holds", |_: &String| Ok(()))
            .build();
        assert!(!plain.reads_input());
    }
}
