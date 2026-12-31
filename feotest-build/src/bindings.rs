//! Host declarations available to the build script. Rust paths originate here.
use serde_yaml::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Scalar accepted by a local service factory.
#[derive(Clone, Copy, Debug)]
pub enum Scalar {
    Text,
    Number,
    Integer,
    Unsigned,
    Boolean,
}

/// A typed factory default applied before configuration points are compared.
#[derive(Clone, Copy)]
pub enum DefaultValue<'a> {
    /// A string default.
    Text(&'a str),
    /// A numeric default.
    Number(f64),
    /// A signed integral default.
    Integer(i64),
    /// An unsigned integral default.
    Unsigned(u64),
    /// A boolean default.
    Boolean(bool),
}
impl DefaultValue<'_> {
    fn value(self) -> Value {
        match self {
            Self::Text(s) => Value::String(s.into()),
            Self::Number(n) => Value::Number(n.into()),
            Self::Integer(i) => Value::Number(i.into()),
            Self::Unsigned(u) => Value::Number(u.into()),
            Self::Boolean(b) => Value::Bool(b),
        }
    }
}

/// Calling convention for the local per-sample function.
#[derive(Clone, Copy, Default)]
pub enum Inputs<'a> {
    /// One string passed by reference.
    #[default]
    Text,
    /// A fixed number of typed, positional arguments.
    Positional(&'a [Scalar]),
    /// An adapter accepting the full declared input algebra.
    Structured,
}

/// A named local text service implementation available to the compiler.
pub struct Binding<'a> {
    pub(crate) namespace: &'static str,
    pub(crate) name: &'a str,
    pub(crate) path: &'a str,
    inputs: Inputs<'a>,
    defaults: &'a [(&'a str, DefaultValue<'a>)],
    covariates: &'a [(&'a str, &'a str)],
    parameters: Option<&'a [(&'a str, Scalar)]>,
}

impl<'a> Binding<'a> {
    /// Set the input signature checked against every corpus entry.
    #[must_use]
    pub const fn with_inputs(mut self, inputs: Inputs<'a>) -> Self {
        self.inputs = inputs;
        self
    }

    /// Supply defaults for optional factory parameters.
    #[must_use]
    pub const fn with_defaults(mut self, defaults: &'a [(&'a str, DefaultValue<'a>)]) -> Self {
        self.defaults = defaults;
        self
    }

    /// Add named configuration covariates supplied by nullary host functions.
    #[must_use]
    pub const fn with_covariates(mut self, fields: &'a [(&'a str, &'a str)]) -> Self {
        self.covariates = fields;
        self
    }

    /// Bind a transport factory for the built-in language-model type.
    /// The factory takes `ModelConfiguration` and returns an invoker over `DeclaredInput`.
    #[must_use]
    pub const fn language_model_adapter(path: &'a str) -> Self {
        Self {
            namespace: "model-adapter",
            ..Self::bare("language-model", path)
        }
    }

    /// Register a named response transformation for a generated typed view.
    #[must_use]
    pub const fn transform(name: &'a str, path: &'a str) -> Self {
        Self {
            namespace: "transform",
            name,
            path,
            inputs: Inputs::Text,
            defaults: &[],
            covariates: &[],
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
            inputs: Inputs::Text,
            defaults: &[],
            covariates: &[],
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
            inputs: Inputs::Text,
            defaults: &[],
            covariates: &[],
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
            inputs: Inputs::Text,
            defaults: &[],
            covariates: &[],
            parameters: Some(parameters),
        }
    }
}

/// Resolved invoker and the checked baseline configuration in declaration order.
pub struct Resolved {
    pub controls: Option<syn::ImplItemFn>,
    pub covariates: Vec<(String, syn::Path)>,
    pub signature: crate::analysis::inputs::Signature,
    pub name: String,
    pub kind: String,
    pub path: syn::Path,
    pub arguments: Option<Vec<syn::Expr>>,
    pub factors: Vec<(String, String)>,
}

struct Registration<'a> {
    covariates: Vec<(String, syn::Path)>,
    path: syn::Path,
    inputs: Inputs<'a>,
    defaults: &'a [(&'a str, DefaultValue<'a>)],
    parameters: Option<&'a [(&'a str, Scalar)]>,
}

pub struct Registry<'a>(BTreeMap<&'a str, Registration<'a>>);

impl<'a> Registry<'a> {
    pub fn new(bindings: &[Binding<'a>]) -> Result<Self, String> {
        let mut entries = BTreeMap::new();
        for binding in bindings.iter().filter(|b| b.namespace == "type") {
            if binding.name.is_empty()
                || matches!(
                    binding.name,
                    "language-model" | "language-model-judge" | "decision-model"
                )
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
            let mut covariates = Vec::new();
            for (name, path) in binding.covariates {
                if name.is_empty()
                    || matches!(
                        *name,
                        "mavai:assessment/1"
                            | "serviceType"
                            | "configurationName"
                            | "pacing"
                            | "retry"
                    )
                    || !names.insert(name)
                {
                    return Err(format!(
                        "duplicate or reserved configuration covariate {name:?}"
                    ));
                }
                covariates.push((
                    (*name).to_owned(),
                    syn::parse_str(path)
                        .map_err(|e| format!("invalid covariate path {path:?}: {e}"))?,
                ));
            }
            let mut default_names = BTreeSet::new();
            for (name, value) in binding.defaults {
                if !default_names.insert(name)
                    || !binding
                        .parameters
                        .unwrap_or_default()
                        .iter()
                        .any(|(key, kind)| {
                            *key == *name
                                && matches!(
                                    (kind, value),
                                    (Scalar::Text, DefaultValue::Text(_))
                                        | (Scalar::Number, DefaultValue::Number(_))
                                        | (Scalar::Boolean, DefaultValue::Boolean(_))
                                        | (Scalar::Integer, DefaultValue::Integer(_))
                                        | (Scalar::Unsigned, DefaultValue::Unsigned(_))
                                )
                        })
                    || matches!(value,DefaultValue::Number(n) if !n.is_finite())
                {
                    return Err(format!("invalid or duplicate factory default {name:?}"));
                }
            }
            if entries
                .insert(
                    binding.name,
                    Registration {
                        covariates,
                        path,
                        inputs: binding.inputs,
                        defaults: binding.defaults,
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

    pub fn numeric_argument(&self, kind: &str, key: &str) -> Option<usize> {
        self.0
            .get(kind)?
            .parameters?
            .iter()
            .position(|(name, scalar)| *name == key && matches!(scalar, Scalar::Number))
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
        let mut fields = fields.clone();
        for &(key, default) in entry.defaults {
            fields
                .entry(Value::String(key.into()))
                .or_insert_with(|| default.value());
        }
        let parameters = entry.parameters.unwrap_or_default();
        let mut factors = Vec::new();
        for (key, value) in &fields {
            let key = key.as_str().ok_or("configuration keys must be text")?;
            if key == "pacing" {
                factors.push((
                    key.to_owned(),
                    serde_json::to_string(value).map_err(|e| e.to_string())?,
                ));
                continue;
            }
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
                (Value::Number(n), Scalar::Integer) => {
                    let i = n.as_i64().ok_or_else(|| {
                        format!("services.{name}.configuration.{key}: expected signed integer")
                    })?;
                    syn::parse_quote!(#i)
                }
                (Value::Number(n), Scalar::Unsigned) => {
                    let u = n.as_u64().ok_or_else(|| {
                        format!("services.{name}.configuration.{key}: expected unsigned integer")
                    })?;
                    syn::parse_quote!(#u)
                }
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
            controls: None,
            covariates: entry.covariates.clone(),
            signature: entry.inputs.into(),
            name: name.to_owned(),
            kind: kind.to_owned(),
            path: entry.path.clone(),
            arguments: entry.parameters.map(|_| args),
            factors,
        })
    }
}
