//! Compile a contract and services declaration from a consumer's Cargo build script.
use std::{env, fs, path::Path};

use quote::quote;
use serde::{Deserialize, de::DeserializeOwned};
use serde_yaml::Value;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Contract {
    format: String,
    #[serde(rename = "contract")]
    id: String,
    service: String,
    inputs: Vec<String>,
    criteria: [Criterion; 1],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Criterion {
    #[serde(default = "criterion_name")]
    name: String,
    threshold: f64,
    contains: String,
}

fn criterion_name() -> String {
    "criterion-1-contains".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Services {
    format: String,
    services: std::collections::BTreeMap<String, Definition>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    #[serde(rename = "type")]
    kind: String,
    configuration: Value,
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let source = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // Decode YAML scalars first so a boolean or number cannot be coerced to text.
    let value: Value =
        serde_yaml::from_str(&source).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_yaml::from_value(value).map_err(|e| format!("{}: {e}", path.display()))
}

/// Compile a text contract with one normative substring check and a single local service.
///
/// Call once in `build.rs`, passing the service type's YAML name and the Rust
/// path of its invoker in the consuming crate. The invoker accepts `&str`
/// and `&mut feotest::controls::Cost` and returns `Result<String, InvokeError>`.
/// Include `feotest_contract.rs` from Cargo's `OUT_DIR` in the consumer.
///
/// # Errors
///
/// Reports unreadable files, invalid or unsupported declarations, an unresolved
/// service or type, an invalid Rust binding path, or an unavailable output directory.
pub fn compile(
    contract_path: impl AsRef<Path>,
    services_path: impl AsRef<Path>,
    binding: (&str, &str),
) -> Result<(), String> {
    let contract_path = contract_path.as_ref();
    let services_path = services_path.as_ref();
    for path in [contract_path, services_path] {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let contract: Contract = read(contract_path)?;
    contract
        .validate()
        .map_err(|e| format!("{}: {e}", contract_path.display()))?;
    let services: Services = read(services_path)?;
    let definition = services
        .resolve(binding.0)
        .map_err(|e| format!("{}: {e}", services_path.display()))?;
    if !services.services.contains_key(&contract.service) {
        return Err(format!(
            "{}: service {:?} is absent from {}",
            contract_path.display(),
            contract.service,
            services_path.display()
        ));
    }
    let invoker: syn::Path = syn::parse_str(binding.1)
        .map_err(|e| format!("invalid Rust binding path {:?}: {e}", binding.1))?;
    let out = env::var_os("OUT_DIR").ok_or("Cargo build script requires OUT_DIR")?;
    let file = Path::new(&out).join("feotest_contract.rs");
    fs::write(&file, contract.emit(&invoker, &definition.kind))
        .map_err(|e| format!("{}: {e}", file.display()))
}

impl Services {
    fn resolve(&self, binding: &str) -> Result<&Definition, String> {
        if self.format != "mavai-services/1" {
            return Err("format must be mavai-services/1".into());
        }
        if self.services.len() != 1 {
            return Err(
                "services must contain exactly one local service for this compiler version".into(),
            );
        }
        let (name, definition) = self.services.first_key_value().expect("one service");
        if name.is_empty() || definition.kind.is_empty() {
            return Err("services names and type names must be non-empty".into());
        }
        if matches!(
            definition.kind.as_str(),
            "language-model" | "language-model-judge"
        ) || definition.kind != binding
        {
            return Err(format!(
                "services.{name}.type {:?} requires a supported local registration",
                definition.kind
            ));
        }
        if !matches!(&definition.configuration, Value::Mapping(fields) if fields.is_empty()) {
            return Err(format!(
                "services.{name}.configuration must be an empty mapping for this local binding"
            ));
        }
        Ok(definition)
    }
}

impl Contract {
    fn validate(&self) -> Result<(), String> {
        if self.format != "mavai-contract/1" {
            return Err("format must be mavai-contract/1".into());
        }
        if self.id.is_empty() || self.service.is_empty() || self.criteria[0].name.is_empty() {
            return Err("contract, service and criteria[0].name must be non-empty".into());
        }
        if self.inputs.is_empty() {
            return Err("inputs must contain at least one text input".into());
        }
        let rate = self.criteria[0].threshold;
        if !(rate > 0.0 && rate < 1.0) {
            return Err("criteria[0].threshold must be strictly between zero and one".into());
        }
        Ok(())
    }

    fn emit(&self, invoker: &syn::Path, kind: &str) -> String {
        let id = &self.id;
        let service = &self.service;
        let inputs = &self.inputs;
        let Criterion {
            name,
            contains,
            threshold,
        } = &self.criteria[0];
        quote! {
            /// The service contract compiled from the two declarations.
            pub struct Contract;

            /// Text inputs in declaration order.
            pub fn inputs() -> Vec<String> {
                vec![#(String::from(#inputs)),*]
            }

            impl ::feotest::service_contract::ServiceContract for Contract {
                type Input = String;
                type Output = String;

                fn id(&self) -> &'static str { #id }
                fn service_name(&self) -> &'static str { #service }
                fn covariates(&self) -> Vec<::feotest::service_contract::CovariateDeclaration> {
                    use ::feotest::service_contract::{CovariateCategory, CovariateDeclaration};
                    vec![CovariateDeclaration::new("serviceType", CovariateCategory::Configuration)]
                }
                fn resolve_covariates(&self) -> ::feotest::spec::CovariateProfile {
                    ::feotest::spec::CovariateProfile::builder().put("serviceType", #kind).build()
                }
                fn invoke(&self, input: &String, cost: &mut ::feotest::controls::Cost)
                    -> Result<String, ::feotest::model::InvokeError> {
                    let invoke: fn(&str, &mut ::feotest::controls::Cost) -> Result<String, ::feotest::model::InvokeError> = #invoker;
                    invoke(input, cost)
                }
                fn criteria(&self) -> ::feotest::criteria::Criteria<String> {
                    use ::feotest::criteria::{Criteria, Criterion};
                    Criteria::of([Criterion::meeting().pass_rate(#threshold).name(#name)
                        .satisfies("contains", |value: &String| {
                            if value.contains(#contains) { Ok(()) } else {
                                Err(::feotest::model::ContractViolation::new("contains", format!("expected substring {:?}", #contains)))
                            }
                        }).build()])
                }
            }
        }.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse<T: DeserializeOwned>(text: &str) -> Result<T, serde_yaml::Error> {
        serde_yaml::from_value(serde_yaml::from_str(text)?)
    }

    const CONTRACT: &str = r"format: mavai-contract/1
contract: polite-greeting
service: greeter
criteria:
  - name: polite
    threshold: 0.8
    contains: hello
inputs:
  - hello Alice
";
    const SERVICES: &str = r"format: mavai-services/1
services:
  greeter:
    type: local-echo
    configuration: {}
";

    #[test]
    fn accepts_the_minimal_contract_and_derives_its_criterion_name() {
        let contract: Contract = parse(&CONTRACT.replace("- name: polite\n    ", "- ")).unwrap();
        contract.validate().unwrap();
        assert_eq!(contract.criteria[0].name, "criterion-1-contains");
    }

    #[test]
    fn refuses_invalid_contracts_and_unsupported_forms() {
        for (old, new) in [
            ("mavai-contract/1", "mavai-contract/2"),
            ("polite-greeting", "''"),
            ("service: greeter", "service: ''"),
            ("name: polite", "name: ''"),
            ("0.8", "0"),
            ("0.8", "1"),
            ("0.8", ".nan"),
            ("contains: hello", "contains: true"),
            ("  - hello Alice", "  - 17"),
            ("inputs:\n  - hello Alice", "inputs: []"),
            ("contains: hello", "judge: hello"),
            ("contains: hello", "contains: hello\n    optional: true"),
            ("name: polite", "name: polite\n    name: other"),
        ] {
            let source = CONTRACT.replace(old, new);
            let result = parse::<Contract>(&source)
                .map_err(|e| e.to_string())
                .and_then(|c| c.validate());
            assert!(result.is_err(), "{source}");
        }
    }

    #[test]
    fn accepts_only_one_registered_local_type_with_empty_configuration() {
        let valid: Services = parse(SERVICES).unwrap();
        assert!(valid.resolve("local-echo").is_ok());
        assert!(valid.resolve("something-else").is_err());
        for (old, new) in [
            ("mavai-services/1", "mavai-services/2"),
            ("greeter:", "'':"),
            ("local-echo", "language-model"),
            ("local-echo", "language-model-judge"),
            ("type: local-echo", "type: ''"),
            ("{}", "{tone: quiet}"),
            ("{}", "null"),
            ("{}", "[]"),
            ("{}", "{}\n  another: {type: echo, configuration: {}}"),
        ] {
            let source = SERVICES.replace(old, new);
            let binding = if old == "local-echo" {
                new
            } else {
                "local-echo"
            };
            let accepted = parse::<Services>(&source).is_ok_and(|s| s.resolve(binding).is_ok());
            assert!(!accepted, "{source}");
        }
    }
}
