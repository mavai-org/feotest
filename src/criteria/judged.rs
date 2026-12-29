//! What a judged check needs that a plain check does not: the judge, the part
//! of the response it reads, a rubric drawn from the input, and checks that
//! see the input.
//!
//! A criterion knows only its response type. What depends on the contract's
//! input type is made by the contract ([`ServiceContract::rubric`],
//! [`ServiceContract::per_input`]), where the compiler checks the closure
//! against the input type, and carried here with that type erased.
//!
//! [`ServiceContract::rubric`]: crate::service_contract::ServiceContract::rubric
//! [`ServiceContract::per_input`]: crate::service_contract::ServiceContract::per_input

use std::any::{Any, type_name};
use std::fmt;
use std::sync::Arc;

use crate::judging::Judge;
use crate::model::Outcome;

type ErasedRubric = dyn Fn(&dyn Any) -> Option<String> + Send + Sync;
type ErasedInputCheck<T> = dyn Fn(&dyn Any, &T) -> (Outcome, Option<String>) + Send + Sync;
#[derive(Debug)]
pub(super) enum SubjectFailure {
    Transform(crate::model::ContractViolation),
    Selection(crate::model::ContractViolation),
}
type ResponsePart<O> =
    Box<dyn Fn(&O, &mut super::view::Cache) -> Result<String, SubjectFailure> + Send + Sync>;

/// A rubric drawn from each input: made by a contract with
/// [`ServiceContract::rubric`](crate::service_contract::ServiceContract::rubric).
///
/// Where it gives `None` for an input, the judge is not asked for that input.
#[derive(Clone)]
pub struct RubricSource {
    input_type: &'static str,
    source: Arc<ErasedRubric>,
}

impl RubricSource {
    pub(crate) fn of<I: 'static>(
        source: impl Fn(&I) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            input_type: type_name::<I>(),
            source: Arc::new(move |input: &dyn Any| source(downcast::<I>(input, "rubric"))),
        }
    }

    pub(crate) fn rubric_for(&self, input: &dyn Any) -> Option<String> {
        (self.source)(input)
    }
}

impl fmt::Debug for RubricSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RubricSource")
            .field("input_type", &self.input_type)
            .finish_non_exhaustive()
    }
}

/// A deterministic check that sees the input as well as the value under
/// check: made by a contract with
/// [`ServiceContract::per_input`](crate::service_contract::ServiceContract::per_input).
pub struct InputCheck<T> {
    input_type: &'static str,
    check: Arc<ErasedInputCheck<T>>,
}

impl<T: 'static> InputCheck<T> {
    pub(crate) fn of<I: 'static>(
        check: impl Fn(&I, &T) -> Outcome + Send + Sync + 'static,
    ) -> Self {
        Self::observing(move |input, value| (check(input, value), None))
    }

    /// Create a check supplying the bounded excerpt of its obtained selection.
    pub fn observing<I: 'static>(
        check: impl Fn(&I, &T) -> (Outcome, Option<String>) + Send + Sync + 'static,
    ) -> Self {
        Self {
            input_type: type_name::<I>(),
            check: Arc::new(move |input: &dyn Any, value: &T| {
                check(downcast::<I>(input, "per-input check"), value)
            }),
        }
    }
}

impl<T> InputCheck<T> {
    pub(crate) fn check(&self, input: &dyn Any, value: &T) -> Outcome {
        self.observed(input, value).0
    }
    pub(super) fn observed(&self, input: &dyn Any, value: &T) -> (Outcome, Option<String>) {
        (self.check)(input, value)
    }
}

impl<T> fmt::Debug for InputCheck<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InputCheck")
            .field("input_type", &self.input_type)
            .finish_non_exhaustive()
    }
}

/// The input as the type the rubric or check was made for.
///
/// # Panics
///
/// Panics when it is not: the rubric or check was made by a contract with
/// another input type, which the compiler cannot see once the type is
/// erased.
fn downcast<'a, I: 'static>(input: &'a dyn Any, what: &str) -> &'a I {
    input.downcast_ref::<I>().unwrap_or_else(|| {
        panic!(
            "a {what} made for inputs of type {} was used on a contract with another input \
             type: make it with the contract whose criteria use it",
            type_name::<I>()
        )
    })
}

/// The judge a judged check names; choosing what it reads gives a
/// [`JudgedPart`].
///
/// ```
/// use feotest::criteria::{Criteria, Criterion, Judging};
/// use feotest::judging::{Judgement, ScriptedJudge};
///
/// struct Reply { advice: String }
///
/// let safe = ScriptedJudge::named("safe").answering(|_| Judgement::pass());
/// let criterion: Criterion<Reply> = Criterion::meeting().pass_rate(0.9)
///     .name("safe advice")
///     .judged(Judging::by(safe).response(|reply: &Reply| reply.advice.clone()))
///     .build();
/// ```
#[derive(Clone)]
pub struct Judging {
    judge: Arc<dyn Judge>,
}

impl Judging {
    /// Names the judge.
    #[must_use]
    pub fn by(judge: Arc<dyn Judge>) -> Self {
        Self { judge }
    }

    /// The judge reads the part of the response `part` takes from it.
    #[must_use]
    pub fn response<O>(self, part: impl Fn(&O) -> String + Send + Sync + 'static) -> JudgedPart<O> {
        JudgedPart {
            judge: self.judge,
            response: Box::new(move |v, _| Ok(part(v))),
            policy: super::CheckPolicy::default(),
            rubric: None,
        }
    }

    /// Select the material for a judge from a cached response view.
    #[must_use]
    pub fn view<O, V: 'static>(
        self,
        view: super::SharedView<O, V>,
        select: impl Fn(&V) -> Result<String, crate::model::ContractViolation> + Send + Sync + 'static,
    ) -> JudgedPart<O>
    where
        O: 'static,
    {
        JudgedPart {
            judge: self.judge,
            response: Box::new(move |output, cache| {
                let subject = view
                    .value(output, cache)
                    .map_err(SubjectFailure::Transform)?;
                select(subject.as_ref()).map_err(SubjectFailure::Selection)
            }),
            rubric: None,
            policy: super::CheckPolicy::default(),
        }
    }

    /// The judge reads the whole response, which is text.
    #[must_use]
    pub fn whole_response<O: AsRef<str>>(self) -> JudgedPart<O> {
        self.response(|response: &O| response.as_ref().to_owned())
    }
}

impl fmt::Debug for Judging {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Judging")
            .field("judge", &self.judge.name())
            .finish()
    }
}

/// A judge, the part of the response it reads, and optionally a rubric.
pub struct JudgedPart<O> {
    pub(crate) judge: Arc<dyn Judge>,
    pub(super) response: ResponsePart<O>,
    pub(crate) policy: super::CheckPolicy,
    pub(crate) rubric: Option<RubricSource>,
}

impl<O> JudgedPart<O> {
    /// Attach declaration identity, optionality and input applicability.
    #[must_use]
    pub fn scoped(mut self, policy: super::CheckPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// The judge is given a rubric drawn from each input.
    #[must_use]
    pub fn rubric(mut self, source: RubricSource) -> Self {
        self.rubric = Some(source);
        self
    }
}

impl<O> fmt::Debug for JudgedPart<O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JudgedPart")
            .field("judge", &self.judge.name())
            .field("rubric", &self.rubric)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::judging::{Judgement, ScriptedJudge};

    #[test]
    fn a_rubric_is_drawn_from_its_own_input_type() {
        let source = RubricSource::of(|question: &String| Some(format!("about {question}")));
        assert_eq!(
            source.rubric_for(&"dosage".to_owned()),
            Some("about dosage".to_owned())
        );
    }

    #[test]
    #[should_panic(expected = "was used on a contract with another input type")]
    fn a_rubric_used_on_another_input_type_is_a_defect() {
        let source = RubricSource::of(|_: &String| None);
        let _ = source.rubric_for(&7_u32);
    }

    #[test]
    fn an_input_check_sees_the_input_and_the_value() {
        let check = InputCheck::of(|limit: &usize, text: &String| {
            if text.len() <= *limit {
                Ok(())
            } else {
                Err(crate::model::ContractViolation::new("short", "too long"))
            }
        });
        assert!(check.check(&3_usize, &"abc".to_owned()).is_ok());
        assert!(check.check(&2_usize, &"abc".to_owned()).is_err());
    }

    #[test]
    fn the_whole_response_is_read_as_text() {
        let judge = ScriptedJudge::named("j").answering(|_| Judgement::pass());
        let part: JudgedPart<String> = Judging::by(judge).whole_response();
        assert_eq!(
            (part.response)(&"text".to_owned(), &mut super::super::view::Cache::new()).unwrap(),
            "text"
        );
    }
}
