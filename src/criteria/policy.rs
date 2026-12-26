//! Scope and descriptive identity of a postcondition.
use std::{any::Any, sync::Arc};

/// Maximum optional failures allowed among the checks applicable to one input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionalSlack {
    Count(usize),
    Percent(u8),
}

impl OptionalSlack {
    pub(super) fn allowance(self, applicable: usize) -> usize {
        match self {
            Self::Count(n) => n.min(applicable),
            Self::Percent(p) => {
                let p = usize::from(p.min(100));
                applicable / 100 * p + applicable % 100 * p / 100
            }
        }
    }
}

impl std::fmt::Display for OptionalSlack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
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
}

impl From<String> for Identity {
    fn from(name: String) -> Self {
        Self {
            name,
            ..Self::default()
        }
    }
}

type Applies = Arc<dyn Fn(&dyn Any) -> bool + Send + Sync>;

/// Describes one check's declaration and which inputs carry it.
#[derive(Clone, Default)]
pub struct CheckPolicy {
    pub(super) origin: Option<String>,
    pub(super) optional: bool,
    predicate: Option<Applies>,
}

impl CheckPolicy {
    /// Identify the declaration even where another check has the same display name.
    #[must_use]
    pub fn from_origin(origin: impl Into<String>) -> Self {
        Self {
            origin: Some(origin.into()),
            ..Self::default()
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
        Identity {
            name,
            origin: self.origin.clone(),
            optional: self.optional,
        }
    }
}
