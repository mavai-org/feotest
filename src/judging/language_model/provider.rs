//! The providers a language-model judge can call, and the shape of a request
//! to each.
//!
//! Two protocols serve them all: chat completions as `OpenAI` defined it, and
//! Anthropic's messages protocol. A provider is a protocol with its own
//! default endpoint, its credential variable and small differences of body.

use serde_json::{Map, Value, json};

/// A provider of language models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    /// Any endpoint that speaks `OpenAI`'s chat-completions protocol. It has
    /// no default endpoint: `MAVAI_LLM_ENDPOINT` names it.
    OpenAiCompatible,
    /// `OpenAI`.
    OpenAi,
    /// Anthropic, by its own messages protocol.
    Anthropic,
    /// Ollama, for local inference.
    Ollama,
    /// Mistral.
    Mistral,
    /// Apertus, by its public inference endpoint. It does not enforce a
    /// demanded answer format, so no judge can run on it.
    Apertus,
    /// A `LiteLLM` gateway. It has no default endpoint: `MAVAI_LLM_ENDPOINT`
    /// names it.
    LiteLlm,
}

/// What a provider's answer holds: the text, and the token counts when the
/// provider reports them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Answer {
    pub(super) text: String,
    pub(super) tokens: Option<(u64, u64)>,
}

/// The settings a request carries, as the judge declares them.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Sampling {
    pub(super) caching: bool,
    pub(super) thinking: bool,
    pub(super) temperature: Option<f64>,
    pub(super) top_p: Option<f64>,
    pub(super) max_tokens: u32,
}

const ANTHROPIC_VERSION: &str = "2023-06-01";

impl Provider {
    /// The provider's name, as a services file spells it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiCompatible => "openai-compatible",
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::Ollama => "ollama",
            Self::Mistral => "mistral",
            Self::Apertus => "apertus",
            Self::LiteLlm => "litellm",
        }
    }

    /// Where requests go when `MAVAI_LLM_ENDPOINT` is not set.
    pub(super) const fn default_endpoint(self) -> Option<&'static str> {
        match self {
            Self::OpenAiCompatible | Self::LiteLlm => None,
            Self::OpenAi => Some("https://api.openai.com/v1/chat/completions"),
            Self::Anthropic => Some("https://api.anthropic.com/v1/messages"),
            Self::Ollama => Some("http://localhost:11434/api/chat"),
            Self::Mistral => Some("https://api.mistral.ai/v1/chat/completions"),
            Self::Apertus => Some("https://api.publicai.co/v1/chat/completions"),
        }
    }

    /// The vendor's own credential variable, read when `MAVAI_LLM_API_KEY`
    /// is not set.
    pub(super) const fn credential_variable(self) -> Option<&'static str> {
        match self {
            Self::OpenAiCompatible | Self::Ollama => None,
            Self::OpenAi => Some("OPENAI_API_KEY"),
            Self::Anthropic => Some("ANTHROPIC_API_KEY"),
            Self::Mistral => Some("MISTRAL_API_KEY"),
            Self::Apertus => Some("PUBLICAI_API_KEY"),
            Self::LiteLlm => Some("LITELLM_API_KEY"),
        }
    }

    /// Whether a request cannot be made without a credential.
    pub(super) const fn needs_credential(self) -> bool {
        !matches!(self, Self::OpenAiCompatible | Self::Ollama)
    }

    /// Whether a demanded answer format can be sent to the provider.
    pub(super) const fn sends_schema(self) -> bool {
        !matches!(self, Self::Apertus)
    }

    /// The request headers, given the credential (possibly empty).
    pub(super) fn headers(self, credential: &str) -> Vec<(&'static str, String)> {
        let mut headers = vec![("Content-Type", "application/json".to_owned())];
        match self {
            Self::Anthropic => {
                headers.push(("x-api-key", credential.to_owned()));
                headers.push(("anthropic-version", ANTHROPIC_VERSION.to_owned()));
            }
            Self::Ollama => {}
            _ if credential.is_empty() => {}
            _ => headers.push(("Authorization", format!("Bearer {credential}"))),
        }
        headers
    }

    /// The request body: the instruction, the message, the settings, and
    /// the answer format demanded.
    pub(super) fn body(
        self,
        model: &str,
        instruction: &str,
        message: &str,
        sampling: &Sampling,
        schema: &Value,
    ) -> Value {
        match self {
            Self::Anthropic => anthropic_body(model, instruction, message, sampling, schema),
            Self::Ollama => ollama_body(model, instruction, message, sampling, schema),
            Self::OpenAi => {
                let mut body = chat_body(model, instruction, message, sampling, schema);
                // OpenAI names the output ceiling `max_completion_tokens`.
                let ceiling = body["max_tokens"].take();
                let members = body.as_object_mut().expect("the body is an object");
                members.remove("max_tokens");
                members.insert("max_completion_tokens".to_owned(), ceiling);
                body
            }
            Self::OpenAiCompatible | Self::Mistral | Self::Apertus | Self::LiteLlm => {
                chat_body(model, instruction, message, sampling, schema)
            }
        }
    }

    /// The answer in a response body, or why the body does not hold one.
    pub(super) fn answer(self, body: &Value) -> Result<Answer, String> {
        match self {
            Self::Anthropic => anthropic_answer(body),
            Self::Ollama => ollama_answer(body),
            _ => chat_answer(body),
        }
    }
}

fn sampling_members(sampling: &Sampling, members: &mut Map<String, Value>) {
    if let Some(temperature) = sampling.temperature {
        members.insert("temperature".to_owned(), json!(temperature));
    }
    if let Some(top_p) = sampling.top_p {
        members.insert("top_p".to_owned(), json!(top_p));
    }
}

fn chat_body(
    model: &str,
    instruction: &str,
    message: &str,
    sampling: &Sampling,
    schema: &Value,
) -> Value {
    let mut body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": instruction},
            {"role": "user", "content": message},
        ],
        "max_tokens": sampling.max_tokens,
        "response_format": {
            "type": "json_schema",
            "json_schema": {"name": "response", "schema": schema},
        },
    });
    sampling_members(
        sampling,
        body.as_object_mut().expect("the body is an object"),
    );
    body
}

fn anthropic_body(
    model: &str,
    instruction: &str,
    message: &str,
    sampling: &Sampling,
    schema: &Value,
) -> Value {
    let mut body = json!({
        "model": model,
        "system": instruction,
        "max_tokens": sampling.max_tokens,
        "messages": [{"role": "user", "content": message}],
        "output_config": {"format": {"type": "json_schema", "schema": schema}},
    });
    if sampling.caching {
        body["system"] =
            json!([{"type":"text","text":instruction,"cache_control":{"type":"ephemeral"}}]);
    }
    if sampling.thinking {
        body["thinking"] = json!({"type":"adaptive"});
    }
    sampling_members(
        sampling,
        body.as_object_mut().expect("the body is an object"),
    );
    body
}

fn ollama_body(
    model: &str,
    instruction: &str,
    message: &str,
    sampling: &Sampling,
    schema: &Value,
) -> Value {
    let mut options = Map::new();
    // Ollama names the output ceiling `num_predict`, under `options`.
    options.insert("num_predict".to_owned(), json!(sampling.max_tokens));
    sampling_members(sampling, &mut options);
    json!({
        "model": model,
        "stream": false,
        "messages": [
            {"role": "system", "content": instruction},
            {"role": "user", "content": message},
        ],
        "options": options,
        "format": schema,
    })
}

fn tokens(usage: Option<&Value>, input: &str, output: &str) -> Option<(u64, u64)> {
    let usage = usage?;
    Some((usage.get(input)?.as_u64()?, usage.get(output)?.as_u64()?))
}

fn chat_answer(body: &Value) -> Result<Answer, String> {
    let text = body
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .ok_or("the body holds no `choices[0].message.content` text")?;
    Ok(Answer {
        text: text.to_owned(),
        tokens: tokens(body.get("usage"), "prompt_tokens", "completion_tokens"),
    })
}

fn anthropic_answer(body: &Value) -> Result<Answer, String> {
    let blocks = body
        .get("content")
        .and_then(Value::as_array)
        .ok_or("the body holds no `content` blocks")?;
    // With thinking enabled, the text is not the first block: it is the
    // first block of type `text`, wherever it sits.
    let text = blocks
        .iter()
        .find(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        .and_then(|block| block.get("text"))
        .and_then(Value::as_str)
        .ok_or_else(|| {
            let stop = body.get("stop_reason").and_then(Value::as_str);
            format!(
                "the body holds no text block (stop reason: {})",
                stop.unwrap_or("none")
            )
        })?;
    Ok(Answer {
        text: text.to_owned(),
        tokens: tokens(body.get("usage"), "input_tokens", "output_tokens"),
    })
}

fn ollama_answer(body: &Value) -> Result<Answer, String> {
    let text = body
        .pointer("/message/content")
        .and_then(Value::as_str)
        .ok_or("the body holds no `message.content` text")?;
    Ok(Answer {
        text: text.to_owned(),
        tokens: tokens(Some(body), "prompt_eval_count", "eval_count"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Provider; 7] = [
        Provider::OpenAiCompatible,
        Provider::OpenAi,
        Provider::Anthropic,
        Provider::Ollama,
        Provider::Mistral,
        Provider::Apertus,
        Provider::LiteLlm,
    ];

    fn sampling() -> Sampling {
        Sampling {
            caching: false,
            thinking: false,
            temperature: Some(0.0),
            top_p: None,
            max_tokens: 512,
        }
    }

    fn schema() -> Value {
        json!({"type": "object"})
    }

    #[test]
    fn each_provider_is_spelled_as_a_services_file_spells_it() {
        let names: Vec<_> = ALL.iter().map(|p| p.as_str()).collect();
        assert_eq!(
            names,
            [
                "openai-compatible",
                "openai",
                "anthropic",
                "ollama",
                "mistral",
                "apertus",
                "litellm"
            ]
        );
    }

    #[test]
    fn a_chat_body_carries_the_schema_and_only_the_declared_settings() {
        let body = Provider::Mistral.body("m", "sys", "msg", &sampling(), &schema());
        assert_eq!(body["messages"][0]["content"], "sys");
        assert_eq!(body["messages"][1]["content"], "msg");
        assert_eq!(body["max_tokens"], 512);
        assert_eq!(body["temperature"], 0.0);
        assert!(body.get("top_p").is_none());
        assert_eq!(body["response_format"]["json_schema"]["schema"], schema());
    }

    #[test]
    fn openai_names_the_ceiling_its_own_way() {
        let body = Provider::OpenAi.body("m", "sys", "msg", &sampling(), &schema());
        assert_eq!(body["max_completion_tokens"], 512);
        assert!(body.get("max_tokens").is_none());
    }

    #[test]
    fn anthropic_puts_the_instruction_on_top_and_the_schema_in_output_config() {
        let body = Provider::Anthropic.body("m", "sys", "msg", &sampling(), &schema());
        assert_eq!(body["system"], "sys");
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["output_config"]["format"]["schema"], schema());
    }

    #[test]
    fn ollama_nests_its_settings_and_sends_the_schema_as_its_format() {
        let body = Provider::Ollama.body("m", "sys", "msg", &sampling(), &schema());
        assert_eq!(body["stream"], false);
        assert_eq!(body["options"]["num_predict"], 512);
        assert_eq!(body["options"]["temperature"], 0.0);
        assert_eq!(body["format"], schema());
    }

    #[test]
    fn credentials_go_where_each_protocol_expects_them() {
        assert!(
            Provider::OpenAi
                .headers("k")
                .contains(&("Authorization", "Bearer k".to_owned()))
        );
        assert!(
            Provider::Anthropic
                .headers("k")
                .contains(&("x-api-key", "k".to_owned()))
        );
        assert_eq!(Provider::Ollama.headers("k").len(), 1);
        assert_eq!(Provider::OpenAiCompatible.headers("").len(), 1);
    }

    #[test]
    fn a_chat_answer_carries_its_token_counts_when_reported() {
        let body = json!({
            "choices": [{"message": {"content": "{}"}}],
            "usage": {"prompt_tokens": 12, "completion_tokens": 3},
        });
        let answer = Provider::OpenAi.answer(&body).unwrap();
        assert_eq!(answer.text, "{}");
        assert_eq!(answer.tokens, Some((12, 3)));
        let unreported = json!({"choices": [{"message": {"content": "{}"}}]});
        assert_eq!(Provider::LiteLlm.answer(&unreported).unwrap().tokens, None);
    }

    #[test]
    fn an_anthropic_answer_is_its_first_text_block() {
        let body = json!({
            "content": [{"type": "thinking", "thinking": "..."}, {"type": "text", "text": "{}"}],
            "usage": {"input_tokens": 7, "output_tokens": 2},
        });
        let answer = Provider::Anthropic.answer(&body).unwrap();
        assert_eq!(answer.text, "{}");
        assert_eq!(answer.tokens, Some((7, 2)));
        let none = json!({"content": [], "stop_reason": "max_tokens"});
        let refusal = Provider::Anthropic.answer(&none).unwrap_err();
        assert!(refusal.contains("max_tokens"));
    }

    #[test]
    fn an_ollama_answer_reads_its_eval_counts() {
        let body = json!({"message": {"content": "{}"}, "prompt_eval_count": 4, "eval_count": 1});
        assert_eq!(Provider::Ollama.answer(&body).unwrap().tokens, Some((4, 1)));
    }

    #[test]
    fn a_body_of_the_wrong_shape_has_no_answer() {
        assert!(Provider::OpenAi.answer(&json!({"choices": []})).is_err());
        assert!(Provider::Ollama.answer(&json!({})).is_err());
    }

    #[test]
    fn only_apertus_cannot_be_sent_a_schema() {
        let refusing: Vec<_> = ALL.iter().filter(|p| !p.sends_schema()).collect();
        assert_eq!(refusing, [&Provider::Apertus]);
    }
}
