//! The contract-driven probabilistic test entry point.
//!
//! [`ProbabilisticTest`] is a marker type whose sole role is to host
//! [`ProbabilisticTest::for_contract`](crate::ptest::ProbabilisticTest::for_contract),
//! which binds a test to a [`ServiceContract`](crate::service_contract::ServiceContract)
//! and returns a [`ContractTest`](crate::ptest::ContractTest) builder.

use std::time::Duration;

use crate::controls::{ExecutionConfig, PacingConfig};
use crate::model::BudgetExhaustedBehavior;

/// Entry point for a contract-driven probabilistic test.
///
/// Construct a test with
/// [`ProbabilisticTest::for_contract`](Self::for_contract).
pub struct ProbabilisticTest;

/// Overlay explicitly supplied builder settings on the declared controls.
pub fn apply_config_overrides(
    mut config: ExecutionConfig,
    time_budget: Option<Duration>,
    token_budget: Option<u64>,
    pacing: Option<&PacingConfig>,
    on_budget_exhausted: Option<BudgetExhaustedBehavior>,
) -> ExecutionConfig {
    if let Some(budget) = time_budget {
        config = config.with_time_budget(budget);
    }
    if let Some(budget) = token_budget {
        config = config.with_token_budget(budget);
    }
    if let Some(p) = pacing {
        config = config.pacing(p.clone());
    }
    if let Some(behaviour) = on_budget_exhausted {
        config = config.with_on_budget_exhausted(behaviour);
    }
    config
}
