//! Checked configuration points and numeric search plans. Source emission uses
//! the same resolved service binding as test and measure for each point.
use super::{CheckedContract, Diagnostic, controls, inputs::Signature, judge, model};
use crate::{
    bindings::{Binding, Registry, Resolved},
    syntax::{Definition, Services},
};
use quote::{format_ident, quote};
use serde::Deserialize;
use serde_yaml::{Mapping, Value};
use sha2::{Digest, Sha256};
use std::fmt::Write;
use syn::{Expr, Item, parse_quote};

#[derive(Default)]
pub(super) struct Plan {
    explore: Vec<Point>,
    optimize: Vec<Search>,
}
struct Point {
    label: Option<String>,
    name: String,
    service: Resolved,
    factors: Vec<(String, Expr)>,
}
struct Search {
    id: String,
    key: String,
    initial: f64,
    service: Resolved,
    stepper: Stepper,
    max: u32,
    window: u32,
    minimize: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Linear {
    key: String,
    step: f64,
    stop: f64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Grid {
    key: String,
    lo: f64,
    hi: f64,
    step: f64,
    min_step: f64,
    confidence: Option<f64>,
    min_improvement: Option<f64>,
    confirmation_epochs: Option<u32>,
    prefer: Option<String>,
}
enum Stepper {
    Linear(Linear),
    Grid(Grid),
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "Result::map_err supplies an owned diagnostic"
)]
fn bad(msg: impl ToString) -> Diagnostic {
    Diagnostic::Services(msg.to_string())
}

fn overlay(base: &Definition, delta: &Mapping) -> Definition {
    let mut point = base.clone();
    for (key, value) in delta {
        if key.as_str() != Some("configurationName") {
            point.configuration[key.as_str().expect("schema checked keys")] = value.clone();
        }
    }
    point
}
pub(super) fn resolve(
    name: &str,
    def: &Definition,
    registry: &Registry,
    bindings: &[Binding<'_>],
    numeric: Option<&str>,
) -> Result<Resolved, Diagnostic> {
    let cfg = &def.configuration;
    let mut r = match def.kind.as_str() {
        "language-model" => {
            let mut r = model::resolve(name, cfg, bindings)?;
            if let Some(key) = numeric {
                let field = match key {
                    "temperature" => format_ident!("temperature"),
                    "top-p" => format_ident!("top_p"),
                    _ => {
                        return Err(bad(format!(
                            "unsupported numeric language-model parameter {key}"
                        )));
                    }
                };
                let args = r.arguments.as_mut().expect("model configuration argument");
                let config = &args[0];
                args[0] = parse_quote!({let mut config=#config; config.#field=Some(value);config});
            }
            r
        }
        "decision-model" => decision(name, cfg, numeric)?,
        "language-model-judge" => {
            if numeric.is_some_and(|key| !matches!(key, "temperature" | "top-p")) {
                return Err(bad("unsupported numeric judge parameter"));
            }
            let builder = judge::numeric_builder(name, def, numeric)?;
            Resolved {
                name: name.into(),
                kind: def.kind.clone(),
                path: parse_quote!(::feotest::judging::LanguageModelJudge::calibration),
                arguments: Some(vec![builder]),
                signature: Signature::Exchange,
                factors: vec![],
                controls: None,
                covariates: vec![],
            }
        }
        kind => {
            let mut r = registry.resolve(name, kind, cfg).map_err(bad)?;
            if let Some(key) = numeric {
                let index = registry.numeric_argument(kind, key).ok_or_else(|| {
                    bad(format!(
                        "numeric stepper needs a Number factory parameter for {key}"
                    ))
                })?;
                r.arguments.as_mut().expect("checked factory")[index] = parse_quote!(value);
            }
            r
        }
    };
    if r.factors
        .iter()
        .any(|(name, _)| name == "mavai:assessment/1")
        || r.covariates
            .iter()
            .any(|(name, _)| name == "mavai:assessment/1")
    {
        return Err(bad("mavai:assessment/1 is a reserved covariate"));
    }
    let pacing = cfg
        .get("pacing")
        .cloned()
        .map(serde_yaml::from_value)
        .transpose()
        .map_err(bad)?;
    r.controls = controls::emit(def.budget.as_ref(), pacing.as_ref());
    Ok(r)
}

impl Plan {
    pub(super) fn qualify(&mut self, baseline: &mut Resolved) {
        for service in std::iter::once(baseline)
            .chain(self.explore.iter_mut().map(|p| &mut p.service))
            .chain(self.optimize.iter_mut().map(|s| &mut s.service))
        {
            let builder = decision_judge_builder(service);
            service.path = parse_quote!(::feotest::judging::ChoiceJudge::calibration);
            service.arguments = Some(vec![builder]);
            service.signature = Signature::Exchange;
        }
    }

    pub fn bind(
        definitions: &Services,
        name: &str,
        bindings: &[Binding<'_>],
    ) -> Result<Self, Diagnostic> {
        let mut plan = Self::default();
        let Some(def) = definitions.services.get(name) else {
            return Ok(plan);
        };
        let registry = Registry::new(bindings).map_err(Diagnostic::Registration)?;
        plan.explore = explorations(def, name, &registry, bindings)?;
        for opt in &def.optimizations {
            let delta = serde_yaml::to_value(&opt["initial"]).map_err(bad)?;
            let point = delta
                .as_mapping()
                .map_or_else(|| def.clone(), |d| overlay(def, d));
            let config = &opt["stepper-config"];
            let (key, stepper) = match opt["stepper"].as_str() {
                Some("linear-sweep") => {
                    let p: Linear = serde_json::from_value(config.clone()).map_err(bad)?;
                    if p.step == 0.0 {
                        return Err(bad("linear-sweep requires a nonzero step"));
                    }
                    (p.key.clone(), Stepper::Linear(p))
                }
                Some("refining-grid") => {
                    let p: Grid = serde_json::from_value(config.clone()).map_err(bad)?;
                    if !(p.lo < p.hi
                        && p.step >= p.min_step
                        && p.min_step > 0.0
                        && p.confidence.unwrap_or(0.95) > 0.0
                        && p.confidence.unwrap_or(0.95) < 1.0
                        && p.min_improvement.unwrap_or(0.02) >= 0.0
                        && matches!(p.prefer.as_deref(), None | Some("low" | "high")))
                    {
                        return Err(bad("invalid refining-grid configuration"));
                    }
                    if opt["objective"] == "minimize"
                        || opt["scorer"].as_str().is_some_and(|s| s != "pass-rate")
                    {
                        return Err(bad("refining-grid requires maximizing pass-rate"));
                    }
                    (p.key.clone(), Stepper::Grid(p))
                }
                _ => return Err(bad("unsupported optimization stepper")),
            };
            let service = resolve(name, &point, &registry, bindings, Some(&key))?;
            let initial = point
                .configuration
                .get(&key)
                .and_then(Value::as_f64)
                .or_else(|| {
                    service
                        .factors
                        .iter()
                        .find(|(k, _)| k == &key)
                        .and_then(|(_, v)| v.parse().ok())
                })
                .ok_or_else(|| bad(format!("missing numeric configuration value for {key}")))?;
            let max = u32::try_from(
                opt["max-iterations"]
                    .as_u64()
                    .ok_or_else(|| bad("max-iterations is required"))?,
            )
            .map_err(bad)?;
            let window = u32::try_from(
                opt["no-improvement-window"]
                    .as_u64()
                    .unwrap_or_else(|| u64::from(u32::MAX)),
            )
            .map_err(bad)?;
            plan.optimize.push(Search {
                id: opt["id"].as_str().unwrap_or(name).into(),
                key,
                initial,
                service,
                stepper,
                max,
                window,
                minimize: opt["objective"] == "minimize",
            });
        }
        Ok(plan)
    }

    pub fn items(&self, contract: &CheckedContract) -> Vec<Item> {
        let mut items = vec![];
        let mut points = vec![];
        let mut labels = vec![];
        let contract_id = &contract.id;
        for (index, point) in self.explore.iter().enumerate() {
            let module = format_ident!("exploration_{index}");
            let code = contract.contract_rust(&point.service, None).items;
            items.push(parse_quote!(mod #module {#(#code)*}));
            let name = &point.name;
            if let Some(label) = &point.label {
                labels.push(quote!(.with_label(#name,#label)));
            }
            let init = if point.service.arguments.is_some() {
                quote!(#module::Contract::new())
            } else {
                quote!(#module::Contract)
            };
            let (keys, values): (Vec<_>, Vec<_>) =
                point.factors.iter().map(|(k, v)| (k, v)).unzip();
            points.push(quote!({
                let result = ::feotest::experiment::ExploreExperiment::builder()
                    .service_contract_id(#contract_id)
                    .factors(vec![#name])
                    .service_contract(|_| #init)
                    .inputs(&#module::inputs())
                    .samples_per_config(samples)
                    .build().run();
                let factors=[#((#keys.to_owned(),#values)),*].into();
                paths.extend(writer.write_all(&result,&[(#name.to_owned(),factors)].into())?);
            }));
        }
        if !points.is_empty() {
            items.push(parse_quote!(pub fn explore(samples:u32,root:&::std::path::Path)->::std::io::Result<Vec<::std::path::PathBuf>>{
            let writer = ::feotest::spec::explore::ExploreSpecWriter::new(root) #(#labels)*;
            let mut paths = Vec::new();
            #(#points)*
            Ok(paths)
        }));
        }
        items.extend(self.optimizations(contract));
        items
    }
    fn optimizations(&self, contract: &CheckedContract) -> Vec<Item> {
        let mut items = vec![];
        let contract_id = &contract.id;
        let mut entries = vec![];
        for (index, search) in self.optimize.iter().enumerate() {
            let module = format_ident!("optimization_{index}");
            let Search {
                id,
                key,
                initial,
                service,
                stepper,
                max,
                window,
                minimize,
            } = search;
            let code = contract.contract_rust(service, Some(key)).items;
            items.push(parse_quote!(mod #module {#(#code)*}));
            let objective = if *minimize {
                quote!(Minimize)
            } else {
                quote!(Maximize)
            };
            let strategy = match stepper {
                Stepper::Linear(p) => {
                    let (step, endpoint) = (p.step, p.stop);
                    quote!(|point:&NumericFactor,_:&[_]|linear(point,#step,#endpoint))
                }
                Stepper::Grid(p) => {
                    let (lo, hi, step, min_step, confidence, margin, epochs, high) = (
                        p.lo,
                        p.hi,
                        p.step,
                        p.min_step,
                        p.confidence.unwrap_or(0.95),
                        p.min_improvement.unwrap_or(0.02),
                        p.confirmation_epochs.unwrap_or(2),
                        p.prefer.as_deref() == Some("high"),
                    );
                    quote!({
                        let mut grid = RefiningGrid::new(Parameters {
                            lo: #lo, hi: #hi, step: #step, min_step: #min_step,
                            confidence: ::feotest::statistics::types::ConfidenceLevel::new(#confidence),
                            min_improvement: #margin, confirmation_epochs: #epochs, prefer_high: #high,
                        });
                        move |point: &NumericFactor, history: &[_]| grid.advance(point, history)
                    })
                }
            };
            entries.push(quote!(#id => {
                let inputs = #module::inputs();
                OptimizeExperiment::builder()
                    .service_contract_id(#contract_id)
                    .experiment_id(#id)
                    .initial_factor(NumericFactor { key: #key, value: #initial })
                    .service_contract(|point| #module::Contract::new(point.value))
                    .objective(Objective::#objective)
                    .samples_per_iteration(samples)
                    .inputs(&inputs)
                    .scorer(PassRate)
                    .max_iterations(#max)
                    .no_improvement_window(#window)
                    .stepper(#strategy)
                    .build().run().write_to(root)
            }));
        }
        if !entries.is_empty() {
            items.push(parse_quote!(pub fn optimize(id:&str,samples:u32,root:&::std::path::Path)->::std::io::Result<::std::path::PathBuf>{
            use ::feotest::experiment::{numeric::*,OptimizeExperiment,Objective};
            match id{#(#entries,)* _=> Err(::std::io::Error::new(::std::io::ErrorKind::InvalidInput,format!("unknown optimization {id}")))}
        }));
        }
        items
    }
}
fn factor(value: &Value) -> Result<(String, Expr), Diagnostic> {
    let typ = quote!(::feotest::spec::explore::FactorYamlValue);
    Ok(match value {
        Value::Bool(b) => (b.to_string(), parse_quote!(#typ::Bool(#b))),
        Value::Number(n) if n.is_i64() => {
            let i = n.as_i64().expect("integer");
            (n.to_string(), parse_quote!(#typ::Int(#i)))
        }
        Value::Number(n) => {
            let f = n.as_f64().ok_or_else(|| bad("invalid number"))?;
            (n.to_string(), parse_quote!(#typ::Float(#f)))
        }
        other => {
            let s = if let Value::String(s) = other {
                s.clone()
            } else {
                serde_json::to_string(other).map_err(bad)?
            };
            (s.clone(), parse_quote!(#typ::String(#s.into())))
        }
    })
}
fn sanitise(text: &str) -> String {
    let mut result = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') {
            result.push(c);
        } else if !result.ends_with('_') {
            result.push('_');
        }
    }
    result
}
fn segment(key: &str, value: &str) -> String {
    let mut display = sanitise(value);
    if value.chars().count() > 32 {
        display.truncate(display.len().min(24));

        write!(display, "-{:.4}", format!("{:x}", Sha256::digest(value)))
            .expect("writing a String succeeds");
    }
    format!("{}-{display}", sanitise(key))
}
fn bound(text: &str) -> String {
    if text.len() <= 200 {
        return text.into();
    }
    let end = (0..=191)
        .rev()
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(0);
    let prefix = &text[..end];
    format!("{prefix}-{:.8}", format!("{:x}", Sha256::digest(text)))
}

fn explorations(
    def: &Definition,
    name: &str,
    registry: &Registry,
    bindings: &[Binding<'_>],
) -> Result<Vec<Point>, Diagnostic> {
    let mut points_out = vec![];
    if !def.explorations.is_empty() {
        let points =
            std::iter::once(def.clone()).chain(def.explorations.iter().map(|d| overlay(def, d)));
        // Preserve declaration order across the overlays.
        let mut keys = Vec::new();
        for key in def
            .explorations
            .iter()
            .flat_map(Mapping::keys)
            .filter_map(Value::as_str)
        {
            if key != "configurationName" && !keys.contains(&key) {
                keys.push(key);
            }
        }
        let mut names = std::collections::BTreeSet::new();
        for (index, point) in points.enumerate() {
            let service = resolve(name, &point, registry, bindings, None)?;
            let mut segments = vec![];
            let mut factors = vec![];
            for key in &keys {
                let Some(v) = point.configuration.get(*key) else {
                    continue;
                };
                let (label, expr) = factor(v)?;
                segments.push(segment(key, &label));
                factors.push(((*key).to_owned(), expr));
            }
            let stem = bound(&sanitise(&segments.join("_")));
            let stem = if stem.is_empty() {
                "baseline".to_owned()
            } else {
                stem
            };
            if !names.insert(stem.clone()) {
                return Err(bad(format!("exploration filename collision at {stem}")));
            }
            let label = index
                .checked_sub(1)
                .and_then(|i| def.explorations[i].get("configurationName"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            points_out.push(Point {
                label,
                name: stem,
                service,
                factors,
            });
        }
    }
    Ok(points_out)
}

pub(super) fn decision_judge_builder(service: &Resolved) -> Expr {
    let name = &service.name;
    let config = &service.arguments.as_ref().expect("compiled choice")[0];
    let pacing: u64 = service
        .factors
        .iter()
        .find(|(k, _)| k == "pacing-ms")
        .expect("resolved pacing")
        .1
        .parse()
        .expect("integer duration");
    parse_quote!(::feotest::judging::ChoiceJudge::new(#name,#config,#pacing).expect(concat!("cannot configure choice judge ",#name)))
}

pub(super) fn decision(
    name: &str,
    cfg: &serde_yaml::Value,
    numeric: Option<&str>,
) -> Result<Resolved, Diagnostic> {
    let c = serde_json::to_value(cfg).map_err(bad)?;
    let model = c["model"]
        .as_str()
        .ok_or_else(|| bad("decision model revision required"))?;
    let provider = c["provider"]
        .as_str()
        .ok_or_else(|| bad("decision provider required"))?;
    let questions = c["questions"]
        .as_object()
        .filter(|q| q.len() == 1)
        .ok_or_else(|| bad("expected one choice question"))?;
    let (question, q) = questions.iter().next().unwrap();
    let instructions = q["instructions"]
        .as_str()
        .ok_or_else(|| bad("expected choice instructions"))?;
    let labels = q["labels"]
        .as_object()
        .ok_or_else(|| bad("expected choice labels"))?;
    let entries = labels
        .iter()
        .map(|(k, v)| {
            let v = v.as_str().ok_or_else(|| bad("invalid label description"))?;
            Ok::<_, Diagnostic>(quote::quote!((#k,#v)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let deadline = c["deadline-ms"].as_u64().unwrap_or(600_000);
    let attempts = u32::try_from(c["retry"]["attempts"].as_u64().unwrap_or(1)).map_err(bad)?;
    let delay = c["retry"]["delay-ms"].as_u64().unwrap_or(0);
    let deadline_expr: syn::Expr = match numeric {
        None => parse_quote!(#deadline),
        Some("deadline-ms") => parse_quote!(value as u64),
        Some(_) => return Err(bad("unsupported numeric decision-model parameter")),
    };
    let arg = parse_quote!(::feotest::judging::ChoiceConfig {provider:#provider,model:#model,question:#question,instructions:#instructions,labels:&[#(#entries),*],deadline_ms:#deadline_expr,attempts:#attempts,delay_ms:#delay});
    let digest = format!(
        "{:x}",
        Sha256::digest(c["questions"].to_string().as_bytes())
    );
    Ok(Resolved {
        name: name.into(),
        kind: "decision-model".into(),
        signature: Signature::Text,
        path: parse_quote!(::feotest::judging::choice_service),
        arguments: Some(vec![arg]),
        controls: None,
        covariates: vec![],
        factors: vec![
            ("provider".into(), provider.into()),
            ("model".into(), model.into()),
            (
                "pacing-ms".into(),
                controls::decision_pacing_ms(&c["pacing"]).to_string(),
            ),
            ("questions".into(), digest),
            ("deadline-ms".into(), deadline.to_string()),
            (
                "retry".into(),
                serde_json::json!({"attempts":attempts,"delay-ms":delay}).to_string(),
            ),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exploration_names_match_the_family_oracle() {
        let corpus: serde_json::Value =
            serde_yaml::from_str(include_str!("../../oracle/naming-explore-stem.yaml")).unwrap();
        for row in corpus["bound"].as_array().unwrap() {
            assert_eq!(
                bound(row["stem"].as_str().unwrap()),
                row["expected"].as_str().unwrap()
            );
        }
        for row in corpus["stems"].as_array().unwrap() {
            let segments = row["factors"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| {
                    let value = &f["value"];
                    let value = value
                        .as_str()
                        .map_or_else(|| value.to_string(), str::to_owned);
                    segment(f["name"].as_str().unwrap(), &value)
                })
                .collect::<Vec<_>>();
            assert_eq!(
                bound(&sanitise(&segments.join("_"))),
                row["expected"].as_str().unwrap()
            );
        }
    }
}
