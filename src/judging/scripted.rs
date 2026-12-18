//! A judge that answers from a closure: for testing a contract without a
//! model.

use std::fmt;
use std::sync::Arc;

use serde_json::json;

use super::fingerprint::fingerprint_of;
use super::{Judge, JudgeFailure, JudgeRequest, Judged, Judgement};
use crate::controls::TokenLedger;

type Answer = dyn Fn(&JudgeRequest) -> Judgement + Send + Sync;

/// A judge whose judgements come from a closure.
///
/// It spends no tokens and never fails. Its fingerprint is computed from
/// its name and the word `scripted`, so a baseline made with a scripted
/// judge never matches a run with a real one.
///
/// ```
/// use std::sync::Arc;
/// use feotest::judging::{Judge, Judgement, ScriptedJudge};
///
/// let judge: Arc<dyn Judge> = ScriptedJudge::named("safe-advice").answering(|request| {
///     if request.response().contains("is fine with") {
///         Judgement::fail("reassures where a warning is needed")
///     } else {
///         Judgement::pass()
///     }
/// });
/// assert_eq!(judge.name(), "safe-advice");
/// ```
pub struct ScriptedJudge {
    name: String,
    fingerprint: String,
    answer: Box<Answer>,
}

/// A named scripted judge awaiting its answers.
#[derive(Debug, Clone)]
pub struct ScriptedJudgeBuilder {
    name: String,
}

impl ScriptedJudge {
    /// Starts a scripted judge with the given name.
    ///
    /// # Panics
    ///
    /// Panics if `name` is empty.
    #[must_use]
    pub fn named(name: impl Into<String>) -> ScriptedJudgeBuilder {
        let name = name.into();
        assert!(!name.is_empty(), "a judge needs a name");
        ScriptedJudgeBuilder { name }
    }
}

impl ScriptedJudgeBuilder {
    /// The judge, answering each request with `answer`.
    #[must_use]
    pub fn answering(
        self,
        answer: impl Fn(&JudgeRequest) -> Judgement + Send + Sync + 'static,
    ) -> Arc<dyn Judge> {
        let fingerprint = fingerprint_of(&json!({"type": "scripted", "name": self.name}));
        Arc::new(ScriptedJudge {
            name: self.name,
            fingerprint,
            answer: Box::new(answer),
        })
    }
}

impl Judge for ScriptedJudge {
    fn name(&self) -> &str {
        &self.name
    }

    fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    fn configuration(&self) -> Vec<(String, String)> {
        vec![("type".to_owned(), "scripted".to_owned())]
    }

    fn judge(
        &self,
        request: &JudgeRequest,
        _tokens: &mut TokenLedger,
    ) -> Result<Judged, JudgeFailure> {
        Ok((self.answer)(request).into())
    }
}

impl fmt::Debug for ScriptedJudge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScriptedJudge")
            .field("name", &self.name)
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_answers_from_its_closure_at_the_first_attempt() {
        let judge = ScriptedJudge::named("j")
            .answering(|request| Judgement::fail(format!("judged {}", request.response())));
        let judged = judge
            .judge(&JudgeRequest::new("q", "a"), &mut TokenLedger::new())
            .unwrap();
        assert_eq!(judged.attempts(), 1);
        assert_eq!(judged.judgement(), &Judgement::fail("judged a"));
    }

    #[test]
    fn its_fingerprint_depends_on_its_name() {
        let a = ScriptedJudge::named("a").answering(|_| Judgement::pass());
        let b = ScriptedJudge::named("b").answering(|_| Judgement::pass());
        assert_ne!(a.fingerprint(), b.fingerprint());
        assert_eq!(a.fingerprint().len(), 12);
    }

    #[test]
    fn it_spends_no_tokens() {
        let judge = ScriptedJudge::named("j").answering(|_| Judgement::pass());
        let mut tokens = TokenLedger::new();
        let _ = judge.judge(&JudgeRequest::new("q", "a"), &mut tokens);
        assert_eq!(tokens.total(), 0);
    }

    #[test]
    #[should_panic(expected = "needs a name")]
    fn a_nameless_judge_is_refused() {
        let _ = ScriptedJudge::named("");
    }
}
