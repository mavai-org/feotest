//! What a judge decides, and how a language model's answer is read as one.

use std::fmt;

use super::{DeliveryCause, Undelivered};

/// What a judge decides about one response.
///
/// Each kind carries what it needs: a pass may come without an
/// explanation; a failure and a cannot-judge always state why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Judgement {
    /// A categorical observation from a decision model.
    Choice(ChoiceJudgement),
    /// The response has the property the judge was asked about.
    Pass {
        /// Why, when the judge said.
        explanation: Option<String>,
    },
    /// The response does not have it.
    Fail {
        /// Why.
        explanation: String,
    },
    /// The material does not allow a decision. The trial is undecided,
    /// never a failure of the service.
    CannotJudge {
        /// Why.
        explanation: String,
    },
}

/// Bounded evidence from one choice decision. Decimal probabilities retain wire precision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChoiceJudgement {
    /// A unique maximum among the three declared labels.
    Selected {
        /// The selected verdict.
        label: ChoiceLabel,
        /// The exact JSON number from the response.
        probability: String,
    },
    /// Several labels shared the maximum.
    Tie,
    /// Explicit abstention at the canonical adapter boundary.
    Abstained,
}

/// Labels admitted for a decision model acting as a judge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChoiceLabel {
    /// Agreement.
    Pass,
    /// Disagreement.
    Fail,
    /// Insufficient evidence.
    CannotJudge,
}
impl ChoiceJudgement {
    /// The selection outcome.
    #[must_use]
    pub const fn cause(&self) -> &'static str {
        match self {
            Self::Selected { .. } => "selected",
            Self::Tie => "tie",
            Self::Abstained => "abstained",
        }
    }
    /// The selected verdict, if one exists.
    #[must_use]
    pub const fn label(&self) -> Option<&'static str> {
        match self {
            Self::Selected { label, .. } => Some(match label {
                ChoiceLabel::Pass => "pass",
                ChoiceLabel::Fail => "fail",
                ChoiceLabel::CannotJudge => "cannot-judge",
            }),
            Self::Tie | Self::Abstained => None,
        }
    }
    /// The exact probability supplied for the selected label.
    #[must_use]
    pub fn probability(&self) -> Option<&str> {
        match self {
            Self::Selected { probability, .. } => Some(probability),
            _ => None,
        }
    }
}

impl Judgement {
    /// A pass, with no explanation.
    #[must_use]
    pub const fn pass() -> Self {
        Self::Pass { explanation: None }
    }

    /// A pass, with the judge's explanation.
    #[must_use]
    pub fn pass_because(explanation: impl Into<String>) -> Self {
        Self::Pass {
            explanation: Some(explanation.into()),
        }
    }

    /// A failure, with the judge's explanation.
    #[must_use]
    pub fn fail(explanation: impl Into<String>) -> Self {
        Self::Fail {
            explanation: explanation.into(),
        }
    }

    /// No decision, with the judge's explanation.
    #[must_use]
    pub fn cannot_judge(explanation: impl Into<String>) -> Self {
        Self::CannotJudge {
            explanation: explanation.into(),
        }
    }

    /// The judge's explanation, when it gave one.
    #[must_use]
    pub fn explanation(&self) -> Option<&str> {
        match self {
            Self::Choice(_) => None,
            Self::Pass { explanation } => explanation.as_deref(),
            Self::Fail { explanation } | Self::CannotJudge { explanation } => Some(explanation),
        }
    }

    /// Reads a language model's answer as a judgement.
    ///
    /// The answer must be one JSON object holding exactly `reasoning`, a
    /// string, and `verdict`, one of `pass`, `fail` and `cannot-judge`: the
    /// judgement schema. The order of the two fields is not checked.
    ///
    /// # Errors
    ///
    /// An answer that does not fit is undelivered, with the cause
    /// [`DeliveryCause::UnusableResponse`] and a message saying why. It is
    /// not asked for again: asking until the answer fits would be sampling
    /// the judge twice.
    pub fn read(answer: &str) -> Result<Self, Undelivered> {
        read_judgement(answer)
            .map_err(|reason| Undelivered::delivery(DeliveryCause::UnusableResponse, reason))
    }

    /// The verdict as the judgement schema spells it: `pass`, `fail` or
    /// `cannot-judge`.
    #[must_use]
    pub const fn verdict(&self) -> &'static str {
        match self {
            Self::Choice(c) => match c.label() {
                Some(label) => label,
                None => "cannot-judge",
            },
            Self::Pass { .. } => "pass",
            Self::Fail { .. } => "fail",
            Self::CannotJudge { .. } => "cannot-judge",
        }
    }
}

impl fmt::Display for Judgement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.explanation() {
            Some(explanation) => write!(f, "{}: {explanation}", self.verdict()),
            None => f.write_str(self.verdict()),
        }
    }
}

/// A judgement, with the attempts it took to obtain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    judgement: Judgement,
    attempts: u32,
}

impl Judged {
    /// A judgement obtained at the given attempt.
    ///
    /// # Panics
    ///
    /// Panics if `attempts` is zero.
    #[must_use]
    pub fn after(judgement: Judgement, attempts: u32) -> Self {
        assert!(attempts > 0, "a judgement takes at least one attempt");
        Self {
            judgement,
            attempts,
        }
    }

    /// The judgement.
    #[must_use]
    pub const fn judgement(&self) -> &Judgement {
        &self.judgement
    }

    /// The judgement, taken out.
    #[must_use]
    pub fn into_judgement(self) -> Judgement {
        self.judgement
    }

    /// The attempts it took: 1 when the first request delivered.
    #[must_use]
    pub const fn attempts(&self) -> u32 {
        self.attempts
    }
}

impl From<Judgement> for Judged {
    /// A judgement obtained at the first attempt.
    fn from(judgement: Judgement) -> Self {
        Self::after(judgement, 1)
    }
}

/// Reads an answer as a judgement, or says why it cannot be used.
fn read_judgement(text: &str) -> Result<Judgement, &'static str> {
    let answer: serde_json::Value =
        serde_json::from_str(text).map_err(|_| "the judge's answer is not JSON")?;
    let object = answer
        .as_object()
        .ok_or("the judge's answer is not a JSON object")?;
    if object.len() != 2 || !object.contains_key("reasoning") || !object.contains_key("verdict") {
        return Err("the judge's answer does not hold exactly `reasoning` and `verdict`");
    }
    let reasoning = object["reasoning"]
        .as_str()
        .ok_or("the judge's `reasoning` is not a string")?;
    match object["verdict"].as_str() {
        Some("pass") => Ok(Judgement::pass_because(reasoning)),
        Some("fail") => Ok(Judgement::fail(reasoning)),
        Some("cannot-judge") => Ok(Judgement::cannot_judge(reasoning)),
        _ => Err("the judge's `verdict` is not one of pass, fail and cannot-judge"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_may_come_without_an_explanation() {
        assert_eq!(Judgement::pass().explanation(), None);
        assert_eq!(Judgement::pass().to_string(), "pass");
    }

    #[test]
    fn a_failure_states_why() {
        let judgement = Judgement::fail("reassures where a warning is needed");
        assert_eq!(judgement.verdict(), "fail");
        assert_eq!(
            judgement.to_string(),
            "fail: reassures where a warning is needed"
        );
    }

    #[test]
    fn a_judgement_converts_to_one_obtained_at_the_first_attempt() {
        let judged = Judged::from(Judgement::cannot_judge("no question given"));
        assert_eq!(judged.attempts(), 1);
        assert_eq!(judged.judgement().verdict(), "cannot-judge");
    }

    #[test]
    #[should_panic(expected = "at least one attempt")]
    fn zero_attempts_are_refused() {
        let _ = Judged::after(Judgement::pass(), 0);
    }

    #[test]
    fn each_verdict_is_read_with_its_reasoning() {
        for (verdict, expected) in [
            ("pass", Judgement::pass_because("r")),
            ("fail", Judgement::fail("r")),
            ("cannot-judge", Judgement::cannot_judge("r")),
        ] {
            let text = format!(r#"{{"reasoning": "r", "verdict": "{verdict}"}}"#);
            assert_eq!(read_judgement(&text), Ok(expected));
        }
    }

    #[test]
    fn an_unusable_answer_is_undelivered_for_that_cause() {
        let undelivered = Judgement::read("{}").unwrap_err();
        assert_eq!(undelivered.cause(), Some(DeliveryCause::UnusableResponse));
        assert!(undelivered.message().contains("exactly `reasoning`"));
    }

    #[test]
    fn field_order_is_not_checked() {
        let text = r#"{"verdict": "pass", "reasoning": "fine"}"#;
        assert_eq!(read_judgement(text), Ok(Judgement::pass_because("fine")));
    }

    #[test]
    fn an_answer_that_does_not_fit_is_unusable_with_its_reason() {
        let cases = [
            ("not json", "is not JSON"),
            ("[1]", "is not a JSON object"),
            (
                r#"{"verdict": "pass"}"#,
                "exactly `reasoning` and `verdict`",
            ),
            (
                r#"{"reasoning": "r", "verdict": "pass", "score": 1}"#,
                "exactly `reasoning` and `verdict`",
            ),
            (r#"{"reasoning": 1, "verdict": "pass"}"#, "is not a string"),
            (r#"{"reasoning": "r", "verdict": "maybe"}"#, "is not one of"),
        ];
        for (text, reason) in cases {
            let refused = read_judgement(text).expect_err(text);
            assert!(refused.contains(reason), "{text}: {refused}");
        }
    }
}
