//! Resolve a judge declaration to a native builder. Credentials and endpoint are runtime inputs.
use super::{Diagnostic, controls};
use crate::syntax::Definition;

use syn::{Expr, parse_quote};

pub fn builder(name: &str, definition: &Definition) -> Result<Expr, Diagnostic> {
    numeric_builder(name, definition, None)
}
pub(super) fn numeric_builder(
    name: &str,
    definition: &Definition,
    numeric: Option<&str>,
) -> Result<Expr, Diagnostic> {
    if definition.kind == "decision-model" {
        let choice = super::experiments::decision(name, &definition.configuration, numeric)?;
        return Ok(super::experiments::decision_judge_builder(&choice));
    }
    if definition.kind != "language-model-judge" {
        return Err(Diagnostic::Services(format!(
            "{name}: expected a language-model-judge"
        )));
    }
    let config = serde_json::to_value(&definition.configuration)
        .map_err(|e| Diagnostic::Services(e.to_string()))?;
    super::model::check_sampling(name, &config)?;
    let error = |key: &str| Diagnostic::Services(format!("services.{name}: unsupported {key}"));
    let provider = provider(&config).ok_or_else(|| error("judge provider"))?;
    let instruction: Expr = if let Some(stock) = config["system-prompt"]["stock"].as_str() {
        parse_quote!(Prompt::stock(#stock))
    } else {
        let text = config["system-prompt"]
            .as_str()
            .ok_or_else(|| error("system-prompt"))?;
        parse_quote!(Prompt::text(#text))
    };
    let mut b: Expr = parse_quote!(LanguageModelJudge::named(#name).provider(Provider::#provider).system_prompt(#instruction));
    if let Some(model) = config["model"].as_str() {
        b = parse_quote!(#b.model(#model));
    }
    if let Some(template) = config["request-template"].as_str() {
        b = parse_quote!(#b.request_template(Prompt::text(#template)));
    }
    if let Some(t) = config["temperature"].as_f64() {
        if t < 0.0 {
            return Err(error("negative temperature"));
        }
        let arg = if numeric == Some("temperature") {
            quote::quote!(value)
        } else {
            quote::quote!(#t)
        };
        b = parse_quote!(#b.temperature(#arg));
    }
    if let Some(p) = config["top-p"].as_f64() {
        let arg = if numeric == Some("top-p") {
            quote::quote!(value)
        } else {
            quote::quote!(#p)
        };
        b = parse_quote!(#b.top_p(#arg));
    }
    if let Some(n) = config["max-tokens"].as_u64() {
        let n = u32::try_from(n).map_err(|_| error("max-tokens range"))?;
        b = parse_quote!(#b.max_tokens(#n));
    }
    if let Some(ms) = config["deadline-ms"].as_u64() {
        b = parse_quote!(#b.deadline(::std::time::Duration::from_millis(#ms)));
    }
    if let Some(n) = config["retry"]["attempts"].as_u64() {
        let n = u32::try_from(n).map_err(|_| error("retry attempts range"))?;
        let delay = config["retry"]["delay-ms"].as_u64().unwrap_or(0);
        b = parse_quote!(#b.retry(#n,::std::time::Duration::from_millis(#delay)));
    }
    if let Some(v) = config.get("pacing") {
        let p: controls::Pacing =
            serde_json::from_value(v.clone()).map_err(|e| Diagnostic::Services(e.to_string()))?;
        let pace = p.rust();
        b = parse_quote!(#b.pacing(#pace));
    }
    if let Some(budget) = &definition.budget {
        if budget.on_exhausted.as_deref() == Some("evaluate-partial") {
            b = parse_quote!(#b.evaluate_partial());
        }
        if let Some(ms) = budget.time_ms {
            b = parse_quote!(#b.time_budget(::std::time::Duration::from_millis(#ms)));
        }
        if let Some(n) = budget.token_charge {
            b = parse_quote!(#b.token_charge(#n));
        }
        if let Some(n) = budget.tokens {
            b = parse_quote!(#b.token_budget(#n));
        }
    }
    if config.get("capabilities").is_some() {
        let caps = super::model::capabilities(&config);
        b = parse_quote!(#b.capabilities(&[#(::feotest::service_contract::model_configuration::Capability::#caps),*]));
    }
    if let Some(enabled) = config["prompt-caching"].as_bool() {
        b = parse_quote!(#b.prompt_caching(#enabled));
    }
    if config["thinking"] == "adaptive" {
        b = parse_quote!(#b.adaptive_thinking());
    } else if config["thinking"] == "none" {
        b = parse_quote!(#b.without_thinking());
    }
    Ok(parse_quote!({
        use ::feotest::judging::{LanguageModelJudge,Prompt,Provider};
        #b.build().expect(concat!("cannot configure judge ",#name))
    }))
}

fn provider(config: &serde_json::Value) -> Option<syn::Ident> {
    let provider: syn::Ident = syn::parse_str(match config["provider"].as_str() {
        None | Some("generic" | "openai-compatible") => "OpenAiCompatible",
        Some("litellm") => "LiteLlm",
        Some("openai") => "OpenAi",
        Some("anthropic") => "Anthropic",
        Some("mistral") => "Mistral",
        Some("ollama") => "Ollama",
        _ => return None,
    })
    .expect("known provider identifier");
    Some(provider)
}
