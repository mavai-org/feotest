//! Static semantics of the text-to-text subset. Only this pass constructs checked IR.
mod rust;

use std::path::Path;

use super::bindings::{Binding, Registry, Resolved};
use super::syntax::{Contract, Criterion, Services};

pub struct TextContract {
    id: String,
    inputs: Vec<String>,
    service: Resolved,
    check: Contains,
}

struct Contains {
    name: String,
    pass_rate: f64,
    substring: String,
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
) -> Result<TextContract, Diagnostic> {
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
    let [criterion] = declaration.criteria;
    Ok(TextContract {
        id: declaration.id,
        inputs: declaration.inputs,
        check: Contains::check(criterion)?,
        service: resolve_service(definitions, &declaration.service, bindings)?,
    })
}

impl Contains {
    fn check(criterion: Criterion) -> Result<Self, Diagnostic> {
        if criterion.name.is_empty() {
            return Err(Diagnostic::Contract(
                "criteria[0].name must be non-empty".into(),
            ));
        }
        if !(criterion.threshold > 0.0 && criterion.threshold < 1.0) {
            return Err(Diagnostic::Contract(
                "criteria[0].threshold must be strictly between zero and one".into(),
            ));
        }
        Ok(Self {
            name: criterion.name,
            pass_rate: criterion.threshold,
            substring: criterion.contains,
        })
    }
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
        let resolved = registry
            .resolve(&service_name, &definition.kind, &definition.configuration)
            .map_err(Diagnostic::Services)?;
        if !definition.explorations.is_empty() {
            let baseline = definition
                .configuration
                .as_mapping()
                .expect("registry checked the configuration");
            let mut points = vec![baseline.clone()];
            for delta in &definition.explorations {
                let mut point = baseline.clone();
                for (key, value) in delta {
                    if key.as_str() != Some("configurationName") {
                        point.insert(key.clone(), value.clone());
                    }
                }
                registry
                    .resolve(
                        &service_name,
                        &definition.kind,
                        &serde_yaml::Value::Mapping(point.clone()),
                    )
                    .map_err(Diagnostic::Services)?;
                if points.contains(&point) {
                    return Err(Diagnostic::Services(format!(
                        "services.{service_name}.explorations: duplicate configuration point"
                    )));
                }
                points.push(point);
            }
        }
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
