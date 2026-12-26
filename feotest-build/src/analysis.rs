//! Static semantics of the text-to-text subset. Only this pass constructs checked IR.
mod rust;

use std::path::Path;

use super::syntax::{Contract, Criterion, Services};

pub struct TextContract {
    id: String,
    inputs: Vec<String>,
    service: ResolvedService,
    check: Contains,
}

struct ResolvedService {
    name: String,
    kind: String,
    invoker: syn::Path,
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
    binding: (&str, &str),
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
        service: resolve_service(definitions, &declaration.service, binding)?,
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
    binding: (&str, &str),
) -> Result<ResolvedService, Diagnostic> {
    if definitions.format != "mavai-services/1" {
        return Err(Diagnostic::Services(
            "format must be mavai-services/1".into(),
        ));
    }
    let mut services = definitions.services;
    if services.len() != 1 {
        return Err(Diagnostic::Services(
            "services must contain exactly one local service for this compiler version".into(),
        ));
    }
    let definition = services
        .remove(name)
        .ok_or_else(|| Diagnostic::MissingService(name.into()))?;
    let kind = definition.kind;
    if kind.is_empty()
        || matches!(kind.as_str(), "language-model" | "language-model-judge")
        || kind != binding.0
    {
        return Err(Diagnostic::Services(format!(
            "services.{name}.type {kind:?} requires a supported local registration"
        )));
    }
    if !definition
        .configuration
        .as_mapping()
        .is_some_and(serde_yaml::Mapping::is_empty)
    {
        return Err(Diagnostic::Services(format!(
            "services.{name}.configuration must be an empty mapping for this local binding"
        )));
    }
    let invoker = syn::parse_str(binding.1).map_err(|e| {
        Diagnostic::Registration(format!("invalid Rust binding path {:?}: {e}", binding.1))
    })?;
    Ok(ResolvedService {
        name: name.into(),
        kind,
        invoker,
    })
}
