//! Bind reader-owned configuration separately from local factory arguments.
use serde::Deserialize;
use syn::{Expr, parse_quote};

#[derive(Deserialize, Default, Clone)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Budget {
    pub(super) time_ms: Option<u64>,
    pub(super) tokens: Option<u64>,
    pub(super) token_charge: Option<u64>,
    pub(super) on_exhausted: Option<String>,
}
#[derive(Deserialize, Default, Clone)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Pacing {
    min_ms_per_sample: Option<u64>,
    max_requests_per_second: Option<f64>,
    max_requests_per_minute: Option<f64>,
}
pub fn emit(budget: Option<&Budget>, pacing: Option<&Pacing>) -> Option<syn::ImplItemFn> {
    if budget.is_none() && pacing.is_none() {
        return None;
    }
    let mut config: Expr = parse_quote!(config);
    if let Some(b) = budget {
        if let Some(ms) = b.time_ms {
            config =
                parse_quote!(#config.with_time_budget(::std::time::Duration::from_millis(#ms)));
        }
        if let Some(n) = b.tokens {
            config = parse_quote!(#config.with_token_budget(#n));
        }
        if let Some(n) = b.token_charge {
            config = parse_quote!(#config.with_static_token_charge(#n));
        }
        let exhaustion = match b.on_exhausted.as_deref() {
            Some("fail") => "Fail",
            Some("evaluate-partial") => "EvaluatePartial",
            _ => "Inconclusive",
        };
        let id: syn::Ident = syn::parse_str(exhaustion).expect("static identifier");
        config = parse_quote!(#config.with_on_budget_exhausted(::feotest::model::BudgetExhaustedBehavior::#id));
    }
    if let Some(p) = pacing {
        let pace = p.rust();
        config = parse_quote!(#config.pacing(#pace));
    }
    Some(
        parse_quote!(fn configure_run(&self,config: ::feotest::controls::ExecutionConfig)->::feotest::controls::ExecutionConfig{#config}),
    )
}

impl Pacing {
    pub(super) fn rust(&self) -> Expr {
        let mut pace: Expr = parse_quote!(::feotest::controls::PacingConfig::new());
        if let Some(ms) = self.min_ms_per_sample {
            pace = parse_quote!(#pace.min_ms_per_sample(#ms));
        }
        if let Some(n) = self.max_requests_per_second {
            pace = parse_quote!(#pace.max_requests_per_second(#n));
        }
        if let Some(n) = self.max_requests_per_minute {
            pace = parse_quote!(#pace.max_requests_per_minute(#n));
        }
        pace
    }
}

pub(super) fn decision_pacing_ms(pacing: &serde_json::Value) -> u64 {
    let explicit = pacing["min-ms-per-sample"].as_u64().unwrap_or(0);
    // Rates are schema-validated as finite and positive. Round up to a whole millisecond.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "schema-validated positive rate rounded up to whole milliseconds"
    )]
    let rate = |key: &str, unit: f64| pacing[key].as_f64().map_or(0, |n| (unit / n).ceil() as u64);
    explicit
        .max(rate("max-requests-per-second", 1000.0))
        .max(rate("max-requests-per-minute", 60000.0))
}
