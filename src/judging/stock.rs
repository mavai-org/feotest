//! The stock instructions shipped with the framework.
//!
//! A stock instruction is a starting point, not a claim of accuracy for any
//! domain: an author who depends on a judgement writes the judge's
//! instruction for their own case and measures the judge with a contract of
//! its own. A published identifier's text never changes; an improved text
//! is published as a new version beside the old one.

/// Whether a judge reads a rubric.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RubricUse {
    /// It reads one: a criterion that names the judge without a rubric is
    /// refused when it is built.
    Required,
    /// It takes none: a criterion that gives it one is refused.
    None,
    /// Not stated: the judge is sent whatever rubric the criterion gives.
    Unstated,
}

/// A stock instruction: its identifier, its text, and what it states about
/// the rubric.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StockInstruction {
    identifier: &'static str,
    text: &'static str,
    rubric_use: RubricUse,
}

impl StockInstruction {
    /// The identifier, `judge/<name>@<version>`.
    #[must_use]
    pub const fn identifier(&self) -> &'static str {
        self.identifier
    }

    /// The instruction's text, sent as the judge's system message.
    #[must_use]
    pub const fn text(&self) -> &'static str {
        self.text
    }

    /// Whether the instruction reads a rubric.
    #[must_use]
    pub const fn rubric_use(&self) -> RubricUse {
        self.rubric_use
    }
}

const STOCK: [StockInstruction; 3] = [
    StockInstruction {
        identifier: "judge/equivalent@1",
        text: include_str!("material/stock/equivalent@1.md"),
        rubric_use: RubricUse::Required,
    },
    StockInstruction {
        identifier: "judge/answers-the-question@1",
        text: include_str!("material/stock/answers-the-question@1.md"),
        rubric_use: RubricUse::None,
    },
    StockInstruction {
        identifier: "judge/refused@1",
        text: include_str!("material/stock/refused@1.md"),
        rubric_use: RubricUse::None,
    },
];

/// The stock instruction published under `identifier`, if this release
/// carries one.
#[must_use]
pub fn stock_instruction(identifier: &str) -> Option<&'static StockInstruction> {
    STOCK
        .iter()
        .find(|instruction| instruction.identifier == identifier)
}

/// Every stock instruction this release carries.
#[must_use]
pub const fn stock_instructions() -> &'static [StockInstruction] {
    &STOCK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_one_carries_three_instructions() {
        let identifiers: Vec<_> = stock_instructions()
            .iter()
            .map(StockInstruction::identifier)
            .collect();
        assert_eq!(
            identifiers,
            [
                "judge/equivalent@1",
                "judge/answers-the-question@1",
                "judge/refused@1"
            ]
        );
    }

    #[test]
    fn the_equivalence_instruction_requires_a_rubric() {
        let equivalent = stock_instruction("judge/equivalent@1").unwrap();
        assert_eq!(equivalent.rubric_use(), RubricUse::Required);
        assert!(equivalent.text().contains("rubric"));
    }

    #[test]
    fn an_unpublished_identifier_is_not_found() {
        assert_eq!(stock_instruction("judge/equivalent@2"), None);
    }
}
