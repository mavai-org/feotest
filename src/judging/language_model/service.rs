//! Text service transport used by compiled contracts. Judge and measured-service accounting stay separate.
use super::{
    ENV_API_KEY, ENV_ENDPOINT, ENV_MODEL, Provider,
    provider::Sampling,
    transport::{Failed, RetryPolicy, post, with_retry},
};
use crate::{
    controls::{Cost, Usage},
    model::{Defect, DeliveryCause, InvokeError, Undelivered},
    service_contract::model_configuration::{ModelConfiguration, ModelProvider},
};

/// Bind a declared text service to its runtime endpoint.
pub fn text_service(
    config: ModelConfiguration,
) -> impl Fn(&str, &mut Cost) -> Result<String, InvokeError> {
    let provider = match config.provider {
        ModelProvider::Generic => Provider::OpenAiCompatible,
        ModelProvider::OpenAi => Provider::OpenAi,
        ModelProvider::Anthropic => Provider::Anthropic,
        ModelProvider::Mistral => Provider::Mistral,
        ModelProvider::Apertus => Provider::Apertus,
        ModelProvider::Ollama => Provider::Ollama,
    };
    let read = |name| std::env::var(name).ok().filter(|s| !s.is_empty());
    let endpoint = read(ENV_ENDPOINT).or_else(|| provider.default_endpoint().map(str::to_owned));
    let model = config.model.map(str::to_owned).or_else(|| read(ENV_MODEL));
    let credential = read(ENV_API_KEY).or_else(|| provider.credential_variable().and_then(read));
    let headers = provider.headers(credential.as_deref().unwrap_or_default());
    let agent = ureq::AgentBuilder::new().timeout(config.deadline).build();
    let sampling = Sampling {
        temperature: config.temperature,
        top_p: config.top_p,
        max_tokens: config.max_tokens,
        caching: config.prompt_caching,
        thinking: config.adaptive_thinking,
    };
    move |input, cost| {
        let endpoint = endpoint
            .as_deref()
            .ok_or_else(|| Defect::new("missing service endpoint"))?;
        let model = model
            .as_deref()
            .ok_or_else(|| Defect::new("missing service model"))?;
        if provider.needs_credential() && credential.is_none() {
            return Err(Defect::new("missing service credential").into());
        }
        let mut body = provider.body(
            model,
            config.system_prompt,
            input,
            &sampling,
            config
                .response_schema
                .as_ref()
                .unwrap_or(&serde_json::Value::Null),
        );
        if config.response_schema.is_none() {
            let key = match provider {
                Provider::Anthropic => "output_config",
                Provider::Ollama => "format",
                _ => "response_format",
            };
            if let Some(members) = body.as_object_mut() {
                members.remove(key);
            }
        }
        let policy = RetryPolicy {
            attempts: u32::try_from(config.attempts)
                .map_err(|_| Defect::new("retry attempts exceed u32"))?,
            delay: config.retry_delay,
        };
        let body = body.to_string();
        let (reply, attempts) = with_retry(Some(policy), || {
            post(&agent, endpoint, &headers, &body, config.deadline)
        });
        let payload = reply.map_err(|failure| match failure {
            Failed::Rejected { status, detail } => {
                InvokeError::Defect(Defect::new(detail).with_status(status))
            }
            Failed::Undelivered { undelivered, .. } => {
                InvokeError::Undelivered(undelivered.after_attempts(attempts))
            }
        })?;
        let answer = provider.answer(&payload).map_err(|e| {
            Undelivered::delivery(DeliveryCause::UnusableResponse, e).after_attempts(attempts)
        })?;
        if let Some((input, output)) = answer.tokens {
            cost.record(Usage::of(provider.as_str(), model, input, output));
        }
        Ok(answer.text)
    }
}
