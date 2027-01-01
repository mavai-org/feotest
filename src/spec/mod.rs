//! Baseline specifications describing expected service behaviour.
//!
//! A specification captures the empirically measured pass rate of a service
//! under known conditions, along with metadata sufficient to reproduce and
//! contextualise the measurement.
//!
//! Specs are serialized to YAML for human readability and diff-friendliness.
//! They are the bridge between measure experiments (which produce them) and
//! probabilistic tests (which consume them).

pub mod baseline;
mod bindings;
pub use bindings::{JudgeBindings, JudgeSite};
pub mod common;
pub mod expiration;
pub mod explore;
pub mod keys;
pub(crate) mod matching;
pub mod namer;
pub mod optimization;
pub mod projection;
mod resolver;
pub(crate) mod selector;

pub use baseline::{BaselineSpec, SpecLoadError};
pub use matching::{ConformanceDetail, MatchResult};
pub use namer::{CovariateProfile, baseline_filename, compute_footprint};
pub use resolver::{SpecResolveError, SpecResolver};
pub use selector::SelectionResult;

/// Reserved identity of the complete assessment performed by a bound contract.
pub const ASSESSMENT_KEY: &str = "mavai:assessment/1";

pub(crate) mod identity;

mod interchange;
