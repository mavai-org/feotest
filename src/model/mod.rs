//! Domain types for trials, outcomes, and sample aggregates.
//!
//! These types form the shared vocabulary of the framework. They are small,
//! explicit, and carry no behaviour beyond construction and access.

mod defect;
mod delivery;
mod invoke_error;
mod outcome;
mod sample;
mod token_row;
pub(crate) mod types;

pub use defect::Defect;
pub use delivery::{DeliveryCause, Undelivered};
pub use invoke_error::InvokeError;
pub use outcome::{ContractViolation, Outcome};
pub use sample::SampleAggregate;
pub use token_row::{TokenCallerKind, TokenRow};
pub use types::{
    BudgetExhaustedBehavior, CostSummary, ExceptionHandling, ExecutionSummary, ExpirationInfo,
    ExpirationStatus, PacingSummary, RunScopedSnapshot, TerminationInfo, TerminationReason,
    TestIdentity, TestIntent, ThresholdOrigin, Warning,
};
