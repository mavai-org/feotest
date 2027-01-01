//! A judge backed by a language model.
//!
//! The judge's instruction is the system message; the user message is the
//! request's default layout or the judge's own template; the answer is
//! demanded in the judgement schema through the provider's structured
//! output. The endpoint and the credential come from the environment:
//! `MAVAI_LLM_ENDPOINT`, then the provider's default; `MAVAI_LLM_API_KEY`,
//! then the provider's own variable. `MAVAI_LLM_MODEL` names the model when
//! the judge does not.

#[cfg(feature = "decision-model")]
mod decision;
#[cfg(feature = "decision-model")]
pub use decision::{ChoiceConfig, ChoiceJudge, choice_service, deployment_id};
mod builder;
mod judge;
mod provider;
mod service;
pub use service::text_service;
#[cfg(test)]
mod released_server;
#[cfg(test)]
mod test_server;
#[cfg(test)]
mod tests;
mod transport;

pub use builder::{JudgeConfigurationError, LanguageModelJudgeBuilder, Prompt};
pub use judge::LanguageModelJudge;
pub use provider::Provider;

/// Where requests go, when set: overrides the provider's default endpoint.
const ENV_ENDPOINT: &str = "MAVAI_LLM_ENDPOINT";
/// The credential, when set: read before the provider's own variable.
const ENV_API_KEY: &str = "MAVAI_LLM_API_KEY";
/// The model, when the judge does not name one.
const ENV_MODEL: &str = "MAVAI_LLM_MODEL";
