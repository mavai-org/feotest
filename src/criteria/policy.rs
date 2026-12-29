//! Scope and descriptive identity of a postcondition.
use std::{any::Any, sync::Arc};

/// Maximum optional failures allowed among the checks applicable to one input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionalSlack {
    Count(usize),
    Percent(u8),
    /// A validated percentage retaining its exact declared spelling.
    AuthoredPercentage(Percentage),
}

/// Exact non-negative percentage, including its source spelling for standings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Percentage {
    spelling: Arc<str>,
    whole: u8,
}

impl std::str::FromStr for Percentage {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let number = text
            .strip_suffix('%')
            .ok_or("percentage requires a % suffix")?;
        let (whole, fraction) = number
            .split_once('.')
            .map_or((number, None), |(w, f)| (w, Some(f)));
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
        if !digits(whole) || fraction.is_some_and(|f| !digits(f)) {
            return Err("expected digits with an optional decimal fraction before %");
        }
        let whole = whole.trim_start_matches('0');
        let whole = if whole.len() > 2 {
            100
        } else {
            whole.parse().unwrap_or(0)
        };
        Ok(Self {
            spelling: Arc::from(text),
            whole,
        })
    }
}

impl Percentage {
    fn allowance(&self, count: usize) -> usize {
        if self.whole == 100 {
            return count;
        }
        let n = count as u128;
        let fractional = self
            .spelling
            .trim_end_matches('%')
            .split_once('.')
            .map_or("", |(_, f)| f);
        // Long multiplication from the least significant digit gives floor(n * 0.f).
        // Only this carry contributes to the final integer failure allowance.
        let carry = fractional.bytes().rev().fold(0u128, |carry, digit| {
            (n * u128::from(digit - b'0') + carry) / 10
        });
        usize::try_from((n * u128::from(self.whole) + carry) / 100)
            .expect("percentage below 100 cannot exceed the population")
    }
}

impl OptionalSlack {
    pub(super) fn allowance(&self, applicable: usize) -> usize {
        match self {
            Self::Count(n) => (*n).min(applicable),
            Self::AuthoredPercentage(percent) => percent.allowance(applicable),
            Self::Percent(p) => {
                let p = usize::from((*p).min(100));
                applicable / 100 * p + applicable % 100 * p / 100
            }
        }
    }
}

impl std::fmt::Display for OptionalSlack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AuthoredPercentage(percent) => f.write_str(&percent.spelling),
            Self::Count(n) => write!(f, "{n}"),
            Self::Percent(p) => write!(f, "{p}%"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Identity {
    pub name: String,
    pub origin: Option<String>,
    pub optional: bool,
    pub input_origin: bool,
    pub form: Option<String>,
    pub path: Option<String>,
    pub expected: Option<String>,
    pub observed: Option<String>,
}

impl From<String> for Identity {
    fn from(name: String) -> Self {
        Self {
            name,
            ..Self::default()
        }
    }
}

type Operand = Arc<dyn Fn(&dyn Any) -> String + Send + Sync>;

type Applies = Arc<dyn Fn(&dyn Any) -> bool + Send + Sync>;

/// Describes one check's declaration and which inputs carry it.
#[derive(Clone, Default)]
pub struct CheckPolicy {
    pub(super) origin: Option<String>,
    pub(super) optional: bool,
    input_origin: bool,
    predicate: Option<Applies>,
    description: Option<(String, String, Option<String>)>,
    expected: Option<Operand>,
}

impl CheckPolicy {
    /// Attach a stable declaration identity and its selector to standings.
    #[must_use]
    pub fn described(mut self, id: &str, form: &str, path: Option<&str>) -> Self {
        self.description = Some((id.into(), form.into(), path.map(str::to_owned)));
        self
    }
    /// Describe the resolved operand for the current declared input occurrence.
    ///
    /// # Panics
    /// Evaluation panics if the input belongs to a different Rust type.
    #[must_use]
    pub fn with_expected<I: 'static>(
        mut self,
        expected: impl Fn(&I) -> &'static str + Send + Sync + 'static,
    ) -> Self {
        self.expected = Some(Arc::new(move |input| {
            expected(input.downcast_ref::<I>().expect("declared input type")).to_owned()
        }));
        self
    }
    /// Identify the declaration even where another check has the same display name.
    #[must_use]
    pub fn from_origin(origin: impl Into<String>) -> Self {
        Self {
            origin: Some(origin.into()),
            ..Self::default()
        }
    }
    /// Identify a check declared among one input's expectations.
    #[must_use]
    pub fn from_input_origin(origin: impl Into<String>) -> Self {
        Self {
            input_origin: true,
            ..Self::from_origin(origin)
        }
    }

    #[must_use]
    pub const fn optional(mut self) -> Self {
        self.optional = true;
        self
    }
    /// Restrict the check to matching inputs. Other inputs contribute no standings row.
    ///
    /// # Panics
    /// Evaluation panics when the contract supplies an input of a different Rust type.
    #[must_use]
    pub fn when<I: 'static>(
        mut self,
        predicate: impl Fn(&I) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.predicate = Some(Arc::new(move |value| {
            predicate(
                value
                    .downcast_ref::<I>()
                    .expect("check applicability and contract input types differ"),
            )
        }));
        self
    }
    pub(super) fn applies(&self, input: Option<&dyn Any>) -> bool {
        self.predicate
            .as_ref()
            .is_none_or(|p| p(input.expect("an input-scoped check requires a sample")))
    }
    pub(super) const fn reads_input(&self) -> bool {
        self.predicate.is_some()
    }
    pub(super) fn identity(&self, name: String) -> Identity {
        self.sample_identity(name, None)
    }
    pub(super) fn sample_identity(&self, name: String, input: Option<&dyn Any>) -> Identity {
        Identity {
            name: self.description.as_ref().map_or(name, |d| d.0.clone()),
            form: self.description.as_ref().map(|d| d.1.clone()),
            path: self.description.as_ref().and_then(|d| d.2.clone()),
            expected: self.expected.as_ref().zip(input).map(|(f, i)| f(i)),
            observed: None,
            origin: self.origin.clone(),
            optional: self.optional,
            input_origin: self.input_origin,
        }
    }
}

#[cfg(test)]
mod percentage_tests {
    use super::Percentage;

    #[test]
    fn exact_floor_and_verbatim_standings() {
        for (text, count, expected) in [
            ("12.50%", 7, 0),
            ("012.500%", 8, 1),
            ("12.50%", 16, 2),
            ("99.999999999999999999999%", 100, 99),
            ("0.0001%", 1_000_000, 1),
            ("000100.50%", 7, 7),
            ("999999999999999999999%", 12, 12),
            ("100%", usize::MAX, usize::MAX),
            ("0%", usize::MAX, 0),
        ] {
            let p = text.parse::<Percentage>().unwrap();
            assert_eq!(p.allowance(count), expected, "{text}");
            assert_eq!(
                super::OptionalSlack::AuthoredPercentage(p).to_string(),
                text
            );
        }
        for text in ["", "1.2", ".5%", "1.%", "+1%", "-1%", "1e0%", "1..2%"] {
            assert!(text.parse::<Percentage>().is_err(), "{text}");
        }
    }
}
