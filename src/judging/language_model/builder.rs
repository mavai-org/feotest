//! Declaring a language-model judge.

use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::judge::LanguageModelJudge;
use super::provider::{Provider, Sampling};
use super::transport::RetryPolicy;
use super::{ENV_API_KEY, ENV_ENDPOINT, ENV_MODEL};
use crate::controls::PacingConfig;
use crate::judging::{
    JUDGEMENT_SCHEMA, JUDGEMENT_SCHEMA_VERSION, REQUEST_LAYOUT_VERSION, RequestTemplate,
    StockInstruction, TemplateRefusal, fingerprint_of, stock_instruction,
};

const DEFAULT_MAX_TOKENS: u32 = 4096;
const DEFAULT_DEADLINE: Duration = Duration::from_secs(600);
const SERVICE_TYPE: &str = "language-model-judge";

/// Text a judge is given: written inline, read from a file, or, for an
/// instruction, one of the stock instructions shipped with the framework.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prompt {
    /// The text itself.
    Text(String),
    /// A file holding the text, read when the judge is built.
    File(PathBuf),
    /// A stock instruction, by its identifier `judge/<name>@<version>`.
    Stock(String),
}

impl Prompt {
    /// The text itself.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }

    /// A file holding the text.
    #[must_use]
    pub fn file(path: impl Into<PathBuf>) -> Self {
        Self::File(path.into())
    }

    /// A stock instruction, by its identifier.
    ///
    /// A stock instruction is a starting point and carries no claim of
    /// accuracy for your domain. Where a verdict depends on the judgement,
    /// write the judge's instruction for your own case and measure the judge
    /// with a contract whose service under test is the judge.
    #[must_use]
    pub fn stock(identifier: impl Into<String>) -> Self {
        Self::Stock(identifier.into())
    }
}

/// Why a judge could not be built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JudgeConfigurationError {
    /// No stock instruction is published under the identifier.
    UnknownStock {
        /// The identifier asked for.
        identifier: String,
    },
    /// A prompt or template file could not be read.
    UnreadableFile {
        /// The file.
        path: PathBuf,
        /// Why.
        reason: String,
    },
    /// The request template is refused.
    RefusedTemplate(TemplateRefusal),
    /// A request template beside a stock instruction, which is written
    /// against the default request.
    TemplateBesideStock {
        /// The stock instruction's identifier.
        stock: String,
    },
    /// No model named, and `MAVAI_LLM_MODEL` not set.
    NoModel,
    /// The provider has no default endpoint, and `MAVAI_LLM_ENDPOINT` is not
    /// set.
    NoEndpoint {
        /// The provider.
        provider: Provider,
    },
    /// The provider needs a credential, and none is set.
    NoCredential {
        /// The provider.
        provider: Provider,
    },
    /// The provider cannot be sent the judgement schema, so no judge can run
    /// on it.
    NoSchema {
        /// The provider.
        provider: Provider,
    },
}

impl fmt::Display for JudgeConfigurationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownStock { identifier } => {
                let published: Vec<_> = crate::judging::stock_instructions()
                    .iter()
                    .map(StockInstruction::identifier)
                    .collect();
                write!(
                    f,
                    "no stock instruction is published as `{identifier}`; this release carries: {}",
                    published.join(", ")
                )
            }
            Self::UnreadableFile { path, reason } => {
                write!(f, "cannot read {}: {reason}", path.display())
            }
            Self::RefusedTemplate(refusal) => {
                write!(f, "the request template is refused: {refusal}")
            }
            Self::TemplateBesideStock { stock } => write!(
                f,
                "a request template cannot stand beside the stock instruction `{stock}`, which is \
                 written against the default request; write the judge's own instruction to use \
                 a template"
            ),
            Self::NoModel => write!(
                f,
                "no model named: name one with `.model(..)` or set {ENV_MODEL}"
            ),
            Self::NoEndpoint { provider } => write!(
                f,
                "provider '{}' has no default endpoint: set {ENV_ENDPOINT}",
                provider.as_str()
            ),
            Self::NoCredential { provider } => {
                write!(
                    f,
                    "provider '{}' needs a credential: set {ENV_API_KEY}",
                    provider.as_str()
                )?;
                if let Some(variable) = provider.credential_variable() {
                    write!(f, " or {variable}")?;
                }
                Ok(())
            }
            Self::NoSchema { provider } => write!(
                f,
                "provider '{}' cannot be sent the judgement schema, and a judge's answer is \
                 demanded in it: choose a provider that supports structured output",
                provider.as_str()
            ),
        }
    }
}

impl std::error::Error for JudgeConfigurationError {}

/// A language-model judge being declared.
///
/// The setters carry the key names of a `language-model-judge` service:
/// `provider`, `model`, `system-prompt`, `request-template`, `temperature`,
/// `top-p`, `max-tokens`, `deadline-ms`, `retry`, `pacing` and the judge's
/// token budget. A setter panics on a value invalid in itself; `build`
/// refuses what depends on files or the environment.
#[derive(Debug, Clone)]
pub struct LanguageModelJudgeBuilder {
    name: String,
    provider: Provider,
    model: Option<String>,
    system_prompt: Option<Prompt>,
    request_template: Option<Prompt>,
    temperature: Option<f64>,
    top_p: Option<f64>,
    max_tokens: u32,
    deadline: Duration,
    capabilities: Option<Vec<String>>,
    prompt_caching: Option<bool>,
    adaptive_thinking: Option<bool>,
    retry: Option<RetryPolicy>,
    pacing: Option<PacingConfig>,
    token_budget: Option<u64>,
    time_budget: Option<Duration>,
    evaluates_partial: bool,
    token_charge: Option<u64>,
}

impl LanguageModelJudgeBuilder {
    pub(super) fn new(name: String) -> Self {
        assert!(!name.is_empty(), "a judge needs a name");
        Self {
            name,
            provider: Provider::OpenAiCompatible,
            model: None,
            system_prompt: None,
            request_template: None,
            temperature: None,
            top_p: None,
            max_tokens: DEFAULT_MAX_TOKENS,
            deadline: DEFAULT_DEADLINE,
            capabilities: None,
            prompt_caching: None,
            adaptive_thinking: None,
            retry: None,
            pacing: None,
            token_budget: None,
            time_budget: None,
            evaluates_partial: false,
            token_charge: None,
        }
    }

    /// Set a wall-clock budget starting at the first judgement in the run.
    #[must_use]
    pub const fn time_budget(mut self, limit: Duration) -> Self {
        self.time_budget = Some(limit);
        self
    }
    /// Evaluate completed trials when this judge's budget is exhausted.
    #[must_use]
    pub const fn evaluate_partial(mut self) -> Self {
        self.evaluates_partial = true;
        self
    }
    /// Add a fixed token charge to the reported usage of each judged sample.
    #[must_use]
    pub const fn token_charge(mut self, n: u64) -> Self {
        self.token_charge = Some(n);
        self
    }

    /// The declared capability set, independent of authored order.
    #[must_use]
    pub fn capabilities(
        mut self,
        names: &[crate::service_contract::model_configuration::Capability],
    ) -> Self {
        let mut caps: Vec<_> = names.iter().map(|s| s.as_str().to_owned()).collect();
        caps.sort();
        caps.dedup();
        self.capabilities = Some(caps);
        self
    }
    /// Apply the declared prompt cache setting to the system instruction.
    #[must_use]
    pub const fn prompt_caching(mut self, enabled: bool) -> Self {
        self.prompt_caching = Some(enabled);
        self
    }
    /// Request adaptive thinking from Anthropic.
    #[must_use]
    pub const fn adaptive_thinking(mut self) -> Self {
        self.adaptive_thinking = Some(true);
        self
    }

    /// Declare the explicit `none` thinking setting in the judge's identity.
    #[must_use]
    pub const fn without_thinking(mut self) -> Self {
        self.adaptive_thinking = Some(false);
        self
    }

    /// The provider; unset, any endpoint that speaks the chat-completions
    /// protocol, named by `MAVAI_LLM_ENDPOINT`.
    #[must_use]
    pub const fn provider(mut self, provider: Provider) -> Self {
        self.provider = provider;
        self
    }

    /// The model; unset, `MAVAI_LLM_MODEL`.
    ///
    /// # Panics
    ///
    /// Panics if `model` is empty.
    #[must_use]
    pub fn model(mut self, model: impl Into<String>) -> Self {
        let model = model.into();
        assert!(!model.is_empty(), "a judge's model cannot be empty");
        self.model = Some(model);
        self
    }

    /// The judge's instruction: what it decides. Required.
    #[must_use]
    pub fn system_prompt(mut self, prompt: Prompt) -> Self {
        self.system_prompt = Some(prompt);
        self
    }

    /// The judge's own user message, in place of the default layout, with
    /// `{{input}}`, `{{response}}` and `{{rubric}}` as placeholders.
    ///
    /// # Panics
    ///
    /// Panics if `template` is a stock prompt: no template is published.
    #[must_use]
    pub fn request_template(mut self, template: Prompt) -> Self {
        assert!(
            !matches!(template, Prompt::Stock(_)),
            "a request template is text or a file; no template is published as stock"
        );
        self.request_template = Some(template);
        self
    }

    /// The sampling temperature; unset, the provider's default.
    ///
    /// # Panics
    ///
    /// Panics if `temperature` is negative or not finite.
    #[must_use]
    pub fn temperature(mut self, temperature: f64) -> Self {
        assert!(
            temperature.is_finite() && temperature >= 0.0,
            "a temperature is finite and not negative, got {temperature}"
        );
        self.temperature = Some(temperature);
        self
    }

    /// Nucleus sampling's `top-p`; unset, the provider's default.
    ///
    /// # Panics
    ///
    /// Panics unless `top_p` is in `(0, 1]`.
    #[must_use]
    pub fn top_p(mut self, top_p: f64) -> Self {
        assert!(
            top_p > 0.0 && top_p <= 1.0,
            "top-p is in (0, 1], got {top_p}"
        );
        self.top_p = Some(top_p);
        self
    }

    /// The ceiling on the answer's tokens; unset, 4096.
    ///
    /// # Panics
    ///
    /// Panics if `max_tokens` is zero.
    #[must_use]
    pub fn max_tokens(mut self, max_tokens: u32) -> Self {
        assert!(max_tokens > 0, "max-tokens must be positive");
        self.max_tokens = max_tokens;
        self
    }

    /// How long one request may take before this framework stops waiting;
    /// unset, ten minutes. Part of the judge's identity: a deadline cuts off
    /// the slow answers.
    ///
    /// # Panics
    ///
    /// Panics if `deadline` is shorter than a millisecond.
    #[must_use]
    pub fn deadline(mut self, deadline: Duration) -> Self {
        assert!(
            deadline >= Duration::from_millis(1),
            "a deadline is at least one millisecond"
        );
        self.deadline = deadline;
        self
    }

    /// Retry a failed delivery: `attempts` requests in all, the first
    /// included, `delay` apart. Only failed deliveries are retried, never
    /// an answer that arrived.
    ///
    /// # Panics
    ///
    /// Panics if `attempts` is zero.
    #[must_use]
    pub fn retry(mut self, attempts: u32, delay: Duration) -> Self {
        assert!(
            attempts > 0,
            "retry attempts count the first request: at least 1"
        );
        self.retry = Some(RetryPolicy { attempts, delay });
        self
    }

    /// Pace the judge's own requests.
    #[must_use]
    pub const fn pacing(mut self, pacing: PacingConfig) -> Self {
        self.pacing = Some(pacing);
        self
    }

    /// The judge's own token budget. It is never the service's.
    ///
    /// # Panics
    ///
    /// Panics if `tokens` is zero.
    #[must_use]
    pub fn token_budget(mut self, tokens: u64) -> Self {
        assert!(tokens > 0, "a token budget must be positive");
        self.token_budget = Some(tokens);
        self
    }

    /// The judge, its files read and its endpoint and credential taken from
    /// the environment.
    ///
    /// # Errors
    ///
    /// See [`JudgeConfigurationError`].
    ///
    /// # Panics
    ///
    /// Panics if no system prompt was given.
    pub fn build(self) -> Result<Arc<LanguageModelJudge>, JudgeConfigurationError> {
        self.build_in(&|variable| {
            std::env::var(variable)
                .ok()
                .filter(|value| !value.is_empty())
        })
    }

    /// The judge, with the environment read through `environment`.
    pub(super) fn build_in(
        self,
        environment: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Arc<LanguageModelJudge>, JudgeConfigurationError> {
        let prompt = self
            .system_prompt
            .clone()
            .unwrap_or_else(|| panic!("judge '{}' needs a system prompt", self.name));
        let provider = self.provider;
        if !provider.sends_schema() {
            return Err(JudgeConfigurationError::NoSchema { provider });
        }
        let (instruction, stock) = resolve_instruction(&prompt)?;
        let template = self.resolve_template(stock)?;
        let model = self
            .model
            .clone()
            .or_else(|| environment(ENV_MODEL))
            .ok_or(JudgeConfigurationError::NoModel)?;
        let endpoint = environment(ENV_ENDPOINT)
            .or_else(|| provider.default_endpoint().map(str::to_owned))
            .ok_or(JudgeConfigurationError::NoEndpoint { provider })?;
        let credential = environment(ENV_API_KEY)
            .or_else(|| provider.credential_variable().and_then(environment))
            .unwrap_or_default();
        if credential.is_empty() && provider.needs_credential() {
            return Err(JudgeConfigurationError::NoCredential { provider });
        }
        let content = self.content(&model, &instruction, template.as_ref());
        Ok(Arc::new(LanguageModelJudge {
            fingerprint: fingerprint_of(&content),
            content,
            provider,
            headers: provider.headers(&credential),
            endpoint,
            model,
            instruction,
            template,
            stock,
            sampling: Sampling {
                caching: self.prompt_caching.unwrap_or(false),
                thinking: self.adaptive_thinking.unwrap_or(false),
                temperature: self.temperature,
                top_p: self.top_p,
                max_tokens: self.max_tokens,
            },
            deadline: self.deadline,
            retry: self.retry,
            pacing_delay: Duration::from_millis(
                self.pacing
                    .as_ref()
                    .map_or(0, PacingConfig::effective_delay_ms),
            ),
            token_budget: self.token_budget,
            time_budget: self.time_budget,
            evaluates_partial: self.evaluates_partial,
            token_charge: self.token_charge,
            schema: serde_json::from_str(JUDGEMENT_SCHEMA).expect("the bundled schema is JSON"),
            agent: ureq::AgentBuilder::new().timeout(self.deadline).build(),
            answered: AtomicBool::new(false),
            last_request: Mutex::new(None),
            name: self.name,
        }))
    }

    fn resolve_template(
        &self,
        stock: Option<&'static StockInstruction>,
    ) -> Result<Option<RequestTemplate>, JudgeConfigurationError> {
        let Some(template) = &self.request_template else {
            return Ok(None);
        };
        if let Some(stock) = stock {
            return Err(JudgeConfigurationError::TemplateBesideStock {
                stock: stock.identifier().to_owned(),
            });
        }
        let text = match template {
            Prompt::Text(text) => text.clone(),
            Prompt::File(path) => read(path)?,
            Prompt::Stock(_) => unreachable!("refused by the setter"),
        };
        RequestTemplate::new(text)
            .map(Some)
            .map_err(JudgeConfigurationError::RefusedTemplate)
    }

    /// The content-determining configuration, as the services file spells
    /// its keys. A key with a default carries the value in force; an
    /// unstated key with no default is absent.
    fn content(&self, model: &str, instruction: &str, template: Option<&RequestTemplate>) -> Value {
        let mut content = Map::new();
        content.insert("type".to_owned(), json!(SERVICE_TYPE));
        content.insert("provider".to_owned(), json!(self.provider.as_str()));
        content.insert("model".to_owned(), json!(model));
        if let Some(temperature) = self.temperature {
            content.insert("temperature".to_owned(), json!(temperature));
        }
        if let Some(top_p) = self.top_p {
            content.insert("top-p".to_owned(), json!(top_p));
        }
        content.insert("max-tokens".to_owned(), json!(self.max_tokens));
        content.insert(
            "deadline-ms".to_owned(),
            json!(u64::try_from(self.deadline.as_millis()).unwrap_or(u64::MAX)),
        );
        content.insert("system-prompt".to_owned(), json!(instruction));
        content.insert(
            "judgement-schema".to_owned(),
            json!(JUDGEMENT_SCHEMA_VERSION),
        );
        match template {
            Some(template) => content.insert("request-template".to_owned(), json!(template.text())),
            None => content.insert("request-layout".to_owned(), json!(REQUEST_LAYOUT_VERSION)),
        };
        if let Some(caps) = &self.capabilities {
            content.insert("capabilities".into(), json!(caps));
        }
        if let Some(caching) = self.prompt_caching {
            content.insert("prompt-caching".into(), json!(caching));
        }
        if let Some(enabled) = self.adaptive_thinking {
            content.insert(
                "thinking".into(),
                json!(if enabled { "adaptive" } else { "none" }),
            );
        }
        Value::Object(content)
    }
}

fn resolve_instruction(
    prompt: &Prompt,
) -> Result<(String, Option<&'static StockInstruction>), JudgeConfigurationError> {
    match prompt {
        Prompt::Text(text) => Ok((text.clone(), None)),
        Prompt::File(path) => Ok((read(path)?, None)),
        Prompt::Stock(identifier) => stock_instruction(identifier)
            .map(|stock| (stock.text().to_owned(), Some(stock)))
            .ok_or_else(|| JudgeConfigurationError::UnknownStock {
                identifier: identifier.clone(),
            }),
    }
}

fn read(path: &PathBuf) -> Result<String, JudgeConfigurationError> {
    std::fs::read_to_string(path).map_err(|error| JudgeConfigurationError::UnreadableFile {
        path: path.clone(),
        reason: error.to_string(),
    })
}
