//! Lower the language-model declaration to a typed, transport-independent factory argument.
use super::{Diagnostic, inputs::Signature};
use crate::bindings::{Binding, Resolved};
use serde_json::Value;
use syn::{Expr, parse_quote};
fn identifier(name: &str) -> syn::Ident {
    syn::parse_str(name).expect("fixed Rust identifier")
}
fn optional<T: quote::ToTokens>(v: Option<T>) -> Expr {
    v.map_or_else(|| parse_quote!(None), |value| parse_quote!(Some(#value)))
}

pub fn resolve(
    name: &str,
    config: &serde_yaml::Value,
    bindings: &[Binding<'_>],
) -> Result<Resolved, Diagnostic> {
    let registration = bindings.iter().find(|b| b.namespace == "model-adapter");
    let (path, signature) = if let Some(adapter) = registration {
        (
            syn::parse_str(adapter.path)
                .map_err(|e| Diagnostic::Registration(format!("language-model adapter: {e}")))?,
            Signature::Structured,
        )
    } else {
        (
            parse_quote!(::feotest::judging::text_service),
            Signature::Text,
        )
    };
    let config = serde_json::to_value(config).map_err(|e| Diagnostic::Services(e.to_string()))?;
    let prompt = config["system-prompt"].as_str().ok_or_else(|| {
        Diagnostic::Services(format!(
            "services.{name}: expected a resolved system prompt"
        ))
    })?;
    let provider = identifier(match config["provider"].as_str() {
        Some("openai") => "OpenAi",
        Some("anthropic") => "Anthropic",
        Some("ollama") => "Ollama",
        Some("mistral") => "Mistral",
        Some("apertus") => "Apertus",
        _ => "Generic",
    });
    check_sampling(name, &config)?;
    let model = optional(config["model"].as_str());
    let temperature = optional(config["temperature"].as_f64());
    let top_p = optional(config["top-p"].as_f64());
    let thinking = config["thinking"] == "adaptive";
    let caching = config["prompt-caching"] == true;
    let max = u32::try_from(config["max-tokens"].as_u64().unwrap_or(4096))
        .map_err(|e| Diagnostic::Services(e.to_string()))?;
    let deadline = config["deadline-ms"].as_u64().unwrap_or(600_000);
    let attempts = config["retry"]["attempts"].as_u64().unwrap_or(1);
    let delay = config["retry"]["delay-ms"].as_u64().unwrap_or(0);
    let caps = capabilities(&config);
    let schema = optional(config.get("response-schema").map(|v| -> Expr {
        let json = v.to_string();
        parse_quote!(#json.parse().expect("validated response schema"))
    }));
    let argument = parse_quote!({
        use ::feotest::service_contract::model_configuration::{ModelConfiguration,ModelProvider};
        ModelConfiguration{provider:ModelProvider::#provider,system_prompt:#prompt,model:#model,temperature:#temperature,top_p:#top_p,adaptive_thinking:#thinking,prompt_caching:#caching,max_tokens:#max,deadline: ::std::time::Duration::from_millis(#deadline),capabilities:&[#(::feotest::service_contract::model_configuration::Capability::#caps),*],response_schema:#schema,attempts:#attempts,retry_delay: ::std::time::Duration::from_millis(#delay)}
    });
    let factors = config
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| {
            (
                k.clone(),
                match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                },
            )
        })
        .collect();
    Ok(Resolved {
        name: name.into(),
        kind: "language-model".into(),
        path,
        signature,
        arguments: Some(vec![argument]),
        factors,
        controls: None,
        covariates: Vec::new(),
    })
}

pub(super) fn check_sampling(name: &str, config: &Value) -> Result<(), Diagnostic> {
    let vendor = config["provider"].as_str().unwrap_or("generic");
    if vendor == "apertus" && config.get("response-schema").is_some() {
        return Err(Diagnostic::Services(format!(
            "services.{name}: apertus cannot encode response-schema"
        )));
    }
    if vendor != "anthropic"
        && (config["thinking"] == "adaptive" || config["prompt-caching"] == true)
    {
        return Err(Diagnostic::Services(format!(
            "services.{name}: {vendor} does not support the requested thinking or prompt-caching setting"
        )));
    }
    if vendor == "anthropic"
        && config["thinking"] == "adaptive"
        && (config.get("temperature").is_some() || config.get("top-p").is_some())
    {
        return Err(Diagnostic::Services(format!(
            "services.{name}: adaptive thinking excludes explicit temperature and top-p"
        )));
    }
    Ok(())
}

pub(super) fn capabilities(config: &Value) -> Vec<syn::Ident> {
    config["capabilities"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| {
            identifier(match v.as_str() {
                Some("image-input") => "ImageInput",
                Some("document-input") => "DocumentInput",
                Some("audio-input") => "AudioInput",
                Some("prompt-caching") => "PromptCaching",
                Some("response-schema") => "ResponseSchema",
                Some("thinking") => "Thinking",
                _ => unreachable!("schema-checked capability"),
            })
        })
        .collect()
}
