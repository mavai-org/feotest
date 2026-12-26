//! Host declarations available to the build script. Rust paths originate here.
use serde_yaml::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Scalar accepted by a local service factory.
#[derive(Clone, Copy, Debug)]
pub enum Scalar {
    Text,
    Number,
    Boolean,
}

/// A named local text service implementation available to the compiler.
pub struct Binding<'a> {
    pub(crate) namespace: &'static str,
    pub(crate) name: &'a str,
    pub(crate) path: &'a str,
    parameters: Option<&'a [(&'a str, Scalar)]>,
}

impl<'a> Binding<'a> {
    /// Register a named response transformation for a generated typed view.
    #[must_use]
    pub const fn transform(name: &'a str, path: &'a str) -> Self {
        Self {
            namespace: "transform",
            name,
            path,
            parameters: None,
        }
    }
    /// Register a predicate over the selected Rust value type.
    #[must_use]
    pub const fn check(name: &'a str, path: &'a str) -> Self {
        Self {
            namespace: "check",
            name,
            path,
            parameters: None,
        }
    }
    /// Register an invoker accepting text and a mutable cost account.
    #[must_use]
    pub const fn bare(name: &'a str, path: &'a str) -> Self {
        Self {
            namespace: "type",
            name,
            path,
            parameters: None,
        }
    }

    /// Register a factory returning a thread-safe text invoker. Parameters are
    /// required, in Rust argument order, with their wire names and scalar types.
    #[must_use]
    pub const fn factory(
        name: &'a str,
        path: &'a str,
        parameters: &'a [(&'a str, Scalar)],
    ) -> Self {
        Self {
            namespace: "type",
            name,
            path,
            parameters: Some(parameters),
        }
    }
}

/// Resolved invoker and the checked baseline configuration in declaration order.
pub struct Resolved {
    pub name: String,
    pub kind: String,
    pub path: syn::Path,
    pub arguments: Option<Vec<syn::Expr>>,
    pub factors: Vec<(String, String)>,
}

struct Registration<'a> {
    path: syn::Path,
    parameters: Option<&'a [(&'a str, Scalar)]>,
}

pub struct Registry<'a>(BTreeMap<&'a str, Registration<'a>>);

impl<'a> Registry<'a> {
    pub fn new(bindings: &[Binding<'a>]) -> Result<Self, String> {
        let mut entries = BTreeMap::new();
        for binding in bindings.iter().filter(|b| b.namespace == "type") {
            if binding.name.is_empty()
                || matches!(binding.name, "language-model" | "language-model-judge")
            {
                return Err(format!("invalid local type name {:?}", binding.name));
            }
            let path = syn::parse_str(binding.path)
                .map_err(|e| format!("invalid Rust binding path {:?}: {e}", binding.path))?;
            let mut names = BTreeSet::new();
            for (name, _) in binding.parameters.unwrap_or_default() {
                if name.is_empty()
                    || matches!(
                        *name,
                        "pacing" | "retry" | "configurationName" | "serviceType"
                    )
                    || !names.insert(name)
                {
                    return Err(format!(
                        "invalid or duplicate parameter {name:?} for {}",
                        binding.name
                    ));
                }
            }
            if entries
                .insert(
                    binding.name,
                    Registration {
                        path,
                        parameters: binding.parameters,
                    },
                )
                .is_some()
            {
                return Err(format!("duplicate service type {:?}", binding.name));
            }
        }
        Ok(Self(entries))
    }

    pub fn bare(&self, name: &str) -> bool {
        self.0
            .get(name)
            .is_some_and(|entry| entry.parameters.is_none())
    }

    pub fn resolve(
        &self,
        name: &str,
        kind: &str,
        configuration: &Value,
    ) -> Result<Resolved, String> {
        let entry = self.0.get(kind).ok_or_else(|| {
            format!("services.{name}.type {kind:?} requires a supported local registration")
        })?;
        let fields = configuration
            .as_mapping()
            .ok_or_else(|| format!("services.{name}.configuration must be a mapping"))?;
        let parameters = entry.parameters.unwrap_or_default();
        let mut factors = Vec::new();
        for (key, value) in fields {
            let key = key.as_str().ok_or("configuration keys must be text")?;
            if !parameters.iter().any(|(param, _)| *param == key) {
                return Err(format!(
                    "services.{name}.configuration: unknown parameter {key:?}"
                ));
            }
            let display = match value {
                Value::String(text) => text.clone(),
                Value::Bool(flag) => flag.to_string(),
                Value::Number(number) => number.to_string(),
                _ => {
                    return Err(format!(
                        "services.{name}.configuration.{key} must be scalar"
                    ));
                }
            };
            factors.push((key.to_owned(), display));
        }
        let mut args = Vec::new();
        for &(key, parameter) in parameters {
            let value = fields
                .get(key)
                .ok_or_else(|| format!("services.{name}.configuration: missing parameter {key}"))?;
            let argument = match (value, parameter) {
                (Value::String(text), Scalar::Text) => syn::parse_quote!(#text),
                (Value::Bool(flag), Scalar::Boolean) => syn::parse_quote!(#flag),
                (Value::Number(number), Scalar::Number) => {
                    let n = number
                        .as_f64()
                        .filter(|v| v.is_finite())
                        .ok_or("expected finite numeric configuration")?;
                    syn::parse_quote!(#n)
                }
                _ => {
                    return Err(format!(
                        "services.{name}.configuration.{key} must be {parameter:?}"
                    ));
                }
            };
            args.push(argument);
        }
        Ok(Resolved {
            name: name.to_owned(),
            kind: kind.to_owned(),
            path: entry.path.clone(),
            arguments: entry.parameters.map(|_| args),
            factors,
        })
    }
}
