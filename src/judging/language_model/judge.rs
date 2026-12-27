//! The language-model judge: asking for a judgement and reading what
//! comes back.

use std::fmt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::builder::LanguageModelJudgeBuilder;
use super::provider::{Answer, Provider, Sampling};
use super::transport::{Failed, RetryPolicy, post, with_retry};
use crate::controls::{TokenLedger, Usage};
use crate::judging::{
    Judge, JudgeFailure, JudgeRequest, Judged, Judgement, RequestTemplate, RubricUse,
    StockInstruction, Undelivered, fingerprint_of,
};
use crate::model::Defect;

/// Statuses that say a judge cannot be reached at all as configured: bad
/// credentials, no permission, no such model or endpoint.
const UNUSABLE_AS_CONFIGURED: [u16; 3] = [401, 403, 404];

/// A judge backed by a language model.
///
/// Its failures are faults in the test's machinery, never evidence about
/// the service under test. A judgement that does not arrive, or cannot be
/// used, leaves the trial undecided. A judge that cannot be used as
/// configured stops the run: a 401, 403 or 404, or any rejection before the
/// judge has returned its first answer, which says the request as
/// configured is wrong. Once it has answered, a rejection is taken to
/// concern that one request.
///
/// ```no_run
/// use std::sync::Arc;
/// use std::time::Duration;
/// use feotest::judging::{Judge, LanguageModelJudge, Prompt, Provider};
///
/// let safe_advice: Arc<dyn Judge> = LanguageModelJudge::named("safe-advice")
///     .provider(Provider::Anthropic)
///     .model("claude-haiku-4-5-20251001")
///     .system_prompt(Prompt::file("prompts/judges/safe-advice.md"))
///     .temperature(0.0)
///     .retry(3, Duration::from_millis(500))
///     .build()?;
/// # Ok::<(), feotest::judging::JudgeConfigurationError>(())
/// ```
pub struct LanguageModelJudge {
    pub(super) name: String,
    pub(super) fingerprint: String,
    pub(super) content: Value,
    pub(super) provider: Provider,
    pub(super) model: String,
    pub(super) endpoint: String,
    pub(super) headers: Vec<(&'static str, String)>,
    pub(super) instruction: String,
    pub(super) template: Option<RequestTemplate>,
    pub(super) stock: Option<&'static StockInstruction>,
    pub(super) sampling: Sampling,
    pub(super) deadline: Duration,
    pub(super) retry: Option<RetryPolicy>,
    pub(super) pacing_delay: Duration,
    pub(super) token_budget: Option<u64>,
    pub(super) time_budget: Option<Duration>,
    pub(super) token_charge: Option<u64>,
    pub(super) evaluates_partial: bool,
    pub(super) schema: Value,
    pub(super) agent: ureq::Agent,
    pub(super) answered: AtomicBool,
    pub(super) last_request: Mutex<Option<Instant>>,
}

impl LanguageModelJudge {
    /// Starts declaring a judge with the given name.
    ///
    /// # Panics
    ///
    /// Panics if `name` is empty.
    #[must_use]
    pub fn named(name: impl Into<String>) -> LanguageModelJudgeBuilder {
        LanguageModelJudgeBuilder::new(name.into())
    }

    /// Invoke the configured judge as a measured service, charging its usage to the service.
    ///
    /// # Errors
    /// Propagates the judge's delivery failures and configuration defects.
    pub fn calibration(
        &self,
        request: &JudgeRequest,
        cost: &mut crate::controls::Cost,
    ) -> Result<String, crate::model::InvokeError> {
        let result = self.judge(request, cost.ledger())?.into_judgement();
        Ok(serde_json::json!({"reasoning":result.explanation().unwrap_or(""),"verdict":result.verdict()}).to_string())
    }

    /// The provider the judge calls.
    #[must_use]
    pub const fn provider(&self) -> Provider {
        self.provider
    }

    /// The model the judge calls, as resolved.
    #[must_use]
    pub fn model(&self) -> &str {
        &self.model
    }

    /// The judge's content-determining configuration: the object its
    /// fingerprint is computed over. Retry, pacing and the token budget are
    /// not in it: they change how many judgements arrive, not what a
    /// judgement says.
    #[must_use]
    pub const fn content_configuration(&self) -> &Value {
        &self.content
    }

    /// The provenance entries: every content-determining key, the long
    /// texts (system prompt, request template) by their fingerprint, then
    /// the stock instruction, retry, pacing and token budget where declared.
    fn provenance(&self) -> Vec<(String, String)> {
        let mut entries: Vec<(String, String)> = Vec::new();
        if let Value::Object(content) = &self.content {
            for (key, value) in content {
                let entry = match (key.as_str(), value) {
                    ("system-prompt" | "request-template", text) => {
                        (format!("{key}-fingerprint"), fingerprint_of(text))
                    }
                    (_, Value::String(text)) => (key.clone(), text.clone()),
                    (_, other) => (key.clone(), other.to_string()),
                };
                entries.push(entry);
            }
        }
        if let Some(stock) = self.stock {
            entries.push((
                "stock-instruction".to_owned(),
                stock.identifier().to_owned(),
            ));
        }
        if let Some(policy) = self.retry {
            entries.push((
                "retry".to_owned(),
                format!(
                    "{} attempts, {} ms apart",
                    policy.attempts,
                    policy.delay.as_millis()
                ),
            ));
        }
        if !self.pacing_delay.is_zero() {
            entries.push((
                "pacing".to_owned(),
                format!("{} ms between requests", self.pacing_delay.as_millis()),
            ));
        }
        if let Some(tokens) = self.token_budget {
            entries.push(("token-budget".to_owned(), tokens.to_string()));
        }
        if let Some(time) = self.time_budget {
            entries.push(("time-budget-ms".into(), time.as_millis().to_string()));
        }
        if let Some(n) = self.token_charge {
            entries.push(("token-charge".into(), n.to_string()));
        }
        if self.evaluates_partial {
            entries.push(("on-exhausted".into(), "evaluate-partial".into()));
        }
        entries
    }

    fn message(&self, request: &JudgeRequest) -> String {
        self.template.as_ref().map_or_else(
            || request.default_message(),
            |template| request.templated_message(template),
        )
    }

    /// Waits until the judge's pacing allows its next request.
    fn pace(&self) {
        if self.pacing_delay.is_zero() {
            return;
        }
        let mut last = self
            .last_request
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(previous) = *last {
            let remaining = self.pacing_delay.saturating_sub(previous.elapsed());
            if !remaining.is_zero() {
                thread::sleep(remaining);
            }
        }
        *last = Some(Instant::now());
    }

    fn attempt(&self, body: &str) -> Result<Answer, Failed> {
        self.pace();
        let payload = post(
            &self.agent,
            &self.endpoint,
            &self.headers,
            body,
            self.deadline,
        )?;
        self.provider
            .answer(&payload)
            .map_err(|reason| Failed::Undelivered {
                undelivered: Undelivered::delivery(
                    crate::judging::DeliveryCause::UnusableResponse,
                    format!("{} answered, but {reason}", self.provider.as_str()),
                ),
                retryable: false,
                retry_after: None,
            })
    }

    fn answered(
        &self,
        answer: &Answer,
        attempts: u32,
        tokens: &mut TokenLedger,
    ) -> Result<Judged, JudgeFailure> {
        self.answered.store(true, Ordering::Release);
        if let Some((input, output)) = answer.tokens {
            tokens.record(
                &self.name,
                Usage::of(self.provider.as_str(), &self.model, input, output),
            );
        } else if self.token_budget.is_some() && self.token_charge.unwrap_or(0) == 0 {
            return Err(Defect::new("judge declares a tokens budget but the provider reports no usage; configure token-charge").into());
        }
        Judgement::read(&answer.text)
            .map(|judgement| Judged::after(judgement, attempts))
            .map_err(|undelivered| undelivered.after_attempts(attempts).into())
    }

    fn rejected(&self, status: u16, detail: &str, attempts: u32) -> JudgeFailure {
        let said = if detail.is_empty() {
            "(empty body)"
        } else {
            detail
        };
        if UNUSABLE_AS_CONFIGURED.contains(&status) || !self.answered.load(Ordering::Acquire) {
            return JudgeFailure::Defect(
                Defect::new(format!(
                    "provider '{}' returned HTTP {status}: {said}",
                    self.provider.as_str()
                ))
                .with_status(status),
            );
        }
        JudgeFailure::Undelivered(
            Undelivered::rejected(
                status,
                format!(
                    "judge '{}': provider '{}' rejected the request with HTTP {status}: {said}",
                    self.name,
                    self.provider.as_str()
                ),
            )
            .after_attempts(attempts),
        )
    }
}

impl Judge for LanguageModelJudge {
    fn name(&self) -> &str {
        &self.name
    }

    fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    fn stock_instruction(&self) -> Option<&'static StockInstruction> {
        self.stock
    }

    fn rubric_use(&self) -> RubricUse {
        if let Some(stock) = self.stock {
            return stock.rubric_use();
        }
        match &self.template {
            Some(template) if !template.reads_rubric() => RubricUse::None,
            _ => RubricUse::Unstated,
        }
    }

    fn configuration(&self) -> Vec<(String, String)> {
        self.provenance()
    }

    fn attempts_allowed(&self) -> u32 {
        self.retry.map_or(1, |policy| policy.attempts)
    }

    fn token_charge(&self) -> u64 {
        self.token_charge.unwrap_or(0)
    }

    fn time_budget(&self) -> Option<Duration> {
        self.time_budget
    }
    fn evaluates_partial(&self) -> bool {
        self.evaluates_partial
    }

    fn token_budget(&self) -> Option<u64> {
        self.token_budget
    }

    fn judge(
        &self,
        request: &JudgeRequest,
        tokens: &mut TokenLedger,
    ) -> Result<Judged, JudgeFailure> {
        let body = self
            .provider
            .body(
                &self.model,
                &self.instruction,
                &self.message(request),
                &self.sampling,
                &self.schema,
            )
            .to_string();
        match with_retry(self.retry, || self.attempt(&body)) {
            (Ok(answer), attempts) => self.answered(&answer, attempts, tokens),
            (Err(Failed::Undelivered { undelivered, .. }), attempts) => {
                Err(undelivered.after_attempts(attempts).into())
            }
            (Err(Failed::Rejected { status, detail }), attempts) => {
                Err(self.rejected(status, &detail, attempts))
            }
        }
    }
}

impl fmt::Debug for LanguageModelJudge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LanguageModelJudge")
            .field("name", &self.name)
            .field("fingerprint", &self.fingerprint)
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}
