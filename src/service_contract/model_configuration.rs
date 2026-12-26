//! Transport-independent language-model configuration produced by a Cargo build script.
//! Endpoint selection and credentials belong to the invocation adapter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModelProvider {
    /// An environment-configured chat completions endpoint.
    Generic,
    OpenAi,
    Anthropic,
    Ollama,
    Mistral,
    Apertus,
}

/// Per-modality and generation capabilities declared by the author.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Capability {
    ImageInput,
    AudioInput,
    DocumentInput,
    ResponseSchema,
    PromptCaching,
    Thinking,
}

/// Authorised generation settings for one local or provider-backed invoker.
#[derive(Clone, Debug)]
pub struct ModelConfiguration {
    pub provider: ModelProvider,
    pub system_prompt: &'static str,
    pub model: Option<&'static str>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub adaptive_thinking: bool,
    pub prompt_caching: bool,
    pub max_tokens: u32,
    pub deadline: std::time::Duration,
    pub capabilities: &'static [Capability],
    pub response_schema: Option<serde_json::Value>,
    pub attempts: u64,
    pub retry_delay: std::time::Duration,
}
