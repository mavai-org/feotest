//! Static semantics of deterministic declarations. Only this pass constructs checked IR.
mod comparison;
pub mod controls;
mod criteria;
pub mod inputs;
mod judge;
mod model;
mod rust;

use std::path::Path;

use super::bindings::{Binding, Registry, Resolved};
use super::syntax::{Contract, Input, Services};

pub struct CheckedContract {
    id: String,
    inputs: inputs::Corpus,
    smoke: bool,
    service: Resolved,
    criteria: criteria::Criteria,
}

pub enum Diagnostic {
    Contract(String),
    Services(String),
    MissingService(String),
    Registration(String),
}

impl Diagnostic {
    pub fn render(self, contract: &Path, services: &Path) -> String {
        match self {
            Self::Contract(msg) => format!("{}: {msg}", contract.display()),
            Self::Services(msg) => format!("{}: {msg}", services.display()),
            Self::MissingService(name) => format!(
                "{}: service {name:?} is absent from {}",
                contract.display(),
                services.display()
            ),
            Self::Registration(msg) => format!("Rust binding registration: {msg}"),
        }
    }
}

pub fn check(
    declaration: Contract,
    definitions: Services,
    bindings: &[Binding<'_>],
) -> Result<CheckedContract, Diagnostic> {
    if declaration.format != "mavai-contract/1" {
        return Err(Diagnostic::Contract(
            "format must be mavai-contract/1".into(),
        ));
    }
    if declaration.id.is_empty() || declaration.service.is_empty() {
        return Err(Diagnostic::Contract(
            "contract and service names must be non-empty".into(),
        ));
    }
    if declaration.inputs.is_empty() {
        return Err(Diagnostic::Contract(
            "inputs must contain at least one text input".into(),
        ));
    }
    let mut criteria = criteria::Criteria::bind(&declaration, bindings)?;
    criteria.resolve_judges(&definitions)?;
    let indexed = declaration
        .inputs
        .iter()
        .any(|i| matches!(i, Input::Expected { .. }));
    let service = resolve_service(definitions, &declaration.service, bindings)?;
    let inputs = inputs::Corpus::bind(
        declaration.inputs,
        &service.signature,
        indexed,
        criteria.judged(),
    )
    .map_err(Diagnostic::Contract)?;
    Ok(CheckedContract {
        id: declaration.id,
        inputs,
        smoke: declaration.intent.as_deref() == Some("smoke"),
        service,
        criteria,
    })
}

fn resolve_service(
    definitions: Services,
    name: &str,
    bindings: &[Binding<'_>],
) -> Result<Resolved, Diagnostic> {
    if definitions.format != "mavai-services/1" {
        return Err(Diagnostic::Services(
            "format must be mavai-services/1".into(),
        ));
    }
    let registry = Registry::new(bindings).map_err(Diagnostic::Registration)?;
    let mut selected = None;
    for (service_name, definition) in definitions.services {
        let builtin = matches!(
            definition.kind.as_str(),
            "language-model" | "language-model-judge"
        );
        if builtin && service_name != name {
            continue;
        }
        let mut resolved = match definition.kind.as_str() {
            "language-model" => model::resolve(&service_name, &definition.configuration, bindings)?,
            "language-model-judge" => {
                let builder = judge::builder(&service_name, &definition)?;
                Resolved {
                    name: service_name.clone(),
                    kind: definition.kind.clone(),
                    path: syn::parse_quote!(::feotest::judging::LanguageModelJudge::calibration),
                    arguments: Some(vec![builder]),
                    signature: inputs::Signature::Exchange,
                    factors: Vec::new(),
                    controls: None,
                    covariates: Vec::new(),
                }
            }
            _ => registry
                .resolve(&service_name, &definition.kind, &definition.configuration)
                .map_err(Diagnostic::Services)?,
        };
        let pacing = definition
            .configuration
            .get("pacing")
            .cloned()
            .map(serde_yaml::from_value)
            .transpose()
            .map_err(|e| Diagnostic::Services(e.to_string()))?;
        resolved.controls = controls::emit(definition.budget.as_ref(), pacing.as_ref());
        if builtin {
            selected = Some(resolved);
            continue;
        }
        validate_grid(&registry, &service_name, &definition, &resolved)?;
        if service_name == name {
            selected = Some(resolved);
        }
    }
    if let Some(resolved) = selected {
        return Ok(resolved);
    }
    if registry.bare(name) {
        return registry
            .resolve(
                name,
                name,
                &serde_yaml::Value::Mapping(serde_yaml::Mapping::new()),
            )
            .map_err(Diagnostic::Services);
    }
    Err(Diagnostic::MissingService(name.into()))
}

fn same_point(a: &[(String, String)], b: &[(String, String)]) -> bool {
    a.len() == b.len() && a.iter().all(|factor| b.contains(factor))
}

fn validate_grid(
    registry: &Registry,
    service_name: &str,
    definition: &crate::syntax::Definition,
    resolved: &Resolved,
) -> Result<(), Diagnostic> {
    for opt in &definition.optimizations {
        if let Some(initial) = opt.get("initial") {
            let mut point = definition.configuration.clone();
            for (key, v) in initial.as_object().into_iter().flatten() {
                if key != "configurationName" {
                    point[key] =
                        serde_yaml::to_value(v).map_err(|e| Diagnostic::Services(e.to_string()))?;
                }
            }
            let checked = registry
                .resolve(service_name, &definition.kind, &point)
                .map_err(Diagnostic::Services)?;
            if same_point(&checked.factors, &resolved.factors) {
                return Err(Diagnostic::Services(
                    "optimization-initial-restates-baseline".into(),
                ));
            }
        }
    }
    if !definition.explorations.is_empty() {
        let baseline = definition
            .configuration
            .as_mapping()
            .expect("registry checked the configuration");
        let mut points = vec![resolved.factors.clone()];
        for delta in &definition.explorations {
            let mut point = baseline.clone();
            for (key, value) in delta {
                if key.as_str() != Some("configurationName") {
                    point.insert(key.clone(), value.clone());
                }
            }
            let checked = registry
                .resolve(
                    service_name,
                    &definition.kind,
                    &serde_yaml::Value::Mapping(point.clone()),
                )
                .map_err(Diagnostic::Services)?;
            if points
                .iter()
                .any(|prior| same_point(prior, &checked.factors))
            {
                return Err(Diagnostic::Services(format!(
                    "services.{service_name}.explorations: duplicate configuration point"
                )));
            }
            points.push(checked.factors);
        }
    }
    Ok(())
}
