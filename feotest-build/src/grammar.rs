//! Structural validation of the YAML data model against the pinned family grammar.
use jsonschema::Validator;
use serde_json::Value;
use std::sync::LazyLock;

#[derive(Clone, Copy)]
pub enum Document {
    Contract,
    Services,
}

static CONTRACT: LazyLock<Validator> = LazyLock::new(|| {
    validator(include_str!(
        "../oracle/schemas/mavai-contract-1.schema.json"
    ))
});
static SERVICES: LazyLock<Validator> = LazyLock::new(|| {
    validator(include_str!(
        "../oracle/schemas/mavai-services-1.schema.json"
    ))
});

pub fn decision_judge(service: &Value) -> Result<(), String> {
    static PROFILE: LazyLock<Validator> = LazyLock::new(|| {
        validator(include_str!(
            "../oracle/schemas/mavai-decision-judge-profile-1.schema.json"
        ))
    });
    PROFILE
        .validate(service)
        .map_err(|e| format!("decision-judge-profile: {e}"))
}

fn validator(schema: &str) -> Validator {
    let schema: Value = serde_json::from_str(schema).expect("embedded oracle schema is JSON");
    jsonschema::draft202012::new(&schema).expect("embedded oracle schema is valid")
}

/// Validate the resolved value with the oracle's existing literal-only operand grammar.
pub fn literal_operand(op: &str, value: &Value) -> Result<(), String> {
    static LITERALS: LazyLock<std::collections::BTreeMap<String, Validator>> =
        LazyLock::new(|| {
            let contract: Value = serde_json::from_str(include_str!(
                "../oracle/schemas/mavai-contract-1.schema.json"
            ))
            .expect("embedded schema");
            contract["$defs"]["expectedEntry"]["properties"]
                .as_object()
                .expect("expected form schema")
                .keys()
                .map(|op| {
                    let schema = serde_json::json!({
                        "$ref": format!("#/$defs/expectedEntry/properties/{op}"),
                        "$defs": contract["$defs"]
                    });
                    (
                        op.clone(),
                        jsonschema::draft202012::new(&schema).expect("embedded operand schema"),
                    )
                })
                .collect()
        });
    LITERALS[op].validate(value).map_err(|e| e.to_string())
}

impl Document {
    pub fn validate(self, value: &Value) -> Result<(), String> {
        let validator = match self {
            Self::Contract => &*CONTRACT,
            Self::Services => &*SERVICES,
        };
        validator
            .validate(value)
            .map_err(|error| format!("{}: {error}", error.instance_path()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    #[derive(Deserialize)]
    struct Manifest {
        corpus: Vec<Case>,
        categories: BTreeMap<String, Category>,
    }

    #[derive(Deserialize)]
    struct Category {
        refusal: String,
    }

    #[derive(Deserialize)]
    struct Case {
        file: String,
        format: String,
        outcome: String,
        category: Option<String>,
        services: Option<String>,
        #[serde(default)]
        requires: Vec<String>,
    }

    fn data(path: &Path) -> Value {
        let yaml: serde_yaml::Value =
            serde_yaml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        serde_json::to_value(yaml).unwrap()
    }

    // A schema can report a whole oneOf as invalid. Changing only the named
    // fault must turn its refusal into acceptance, even for those diagnostics.
    #[test]
    fn each_structural_refusal_is_attributable_to_its_named_rule() {
        #[derive(Deserialize)]
        struct Repair {
            category: String,
            path: String,
            value: Option<Value>,
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("oracle/corpus/invalid");
        let manifest: Manifest =
            serde_yaml::from_str(include_str!("../oracle/manifest.yaml")).unwrap();
        let mut repairs: BTreeMap<String, Repair> =
            serde_json::from_str(include_str!("../tests/grammar/repairs.json")).unwrap();
        for case in manifest.corpus {
            let Some(category) = case.category else {
                continue;
            };
            if manifest.categories[&category].refusal != "structural" {
                continue;
            }
            let repair = repairs
                .remove(&case.file)
                .expect("every structural refusal needs a witness");
            assert_eq!(repair.category, category, "{}", case.file);
            let doc = if case.format == "mavai-contract/1" {
                Document::Contract
            } else {
                Document::Services
            };
            let mut datum = data(&root.join(&case.file));
            assert!(doc.validate(&datum).is_err(), "{}", case.file);
            let (parent, key) = repair.path.rsplit_once('/').unwrap();
            let node = datum.pointer_mut(parent).expect("repair path exists");
            match (node, repair.value) {
                (Value::Object(map), Some(value)) => {
                    map.insert(key.to_owned(), value);
                }
                (Value::Object(map), None) => {
                    assert!(map.remove(key).is_some());
                }
                (Value::Array(array), Some(value)) => array[key.parse::<usize>().unwrap()] = value,
                _ => panic!("invalid repair {}", case.file),
            }
            doc.validate(&datum).unwrap_or_else(|e| {
                panic!(
                    "{} still refused after correcting {category}: {e}",
                    case.file
                )
            });
        }
        assert!(repairs.is_empty(), "orphaned structural witnesses");
    }

    #[test]
    fn omitting_each_required_registration_breaks_the_corresponding_valid_case() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("oracle/corpus/valid");
        let manifest: Manifest =
            serde_yaml::from_str(include_str!("../oracle/manifest.yaml")).unwrap();
        for case in manifest.corpus.iter().filter(|c| c.outcome == "loads") {
            for omitted in &case.requires {
                let mut symbols = crate::symbols::Symbols::default();
                for registration in case.requires.iter().filter(|r| *r != omitted) {
                    let (kind, name) = registration.split_once(':').unwrap();
                    symbols.register(kind, name);
                }
                let (kind, name) = omitted.split_once(':').unwrap();
                symbols.register("wrong-namespace", name);
                let path = root.join(&case.file);
                let result = if case.format == "mavai-contract/1" {
                    let paired = case
                        .services
                        .as_ref()
                        .map(|file| crate::read(&root.join(file), Document::Services).unwrap());
                    paired
                        .as_ref()
                        .map_or(Ok(()), |s| crate::semantics::services(s, &symbols))
                        .and_then(|()| {
                            crate::semantics::contract(
                                &crate::read(&path, Document::Contract).unwrap(),
                                paired.as_ref(),
                                &symbols,
                            )
                        })
                } else {
                    crate::semantics::services(
                        &crate::read(&path, Document::Services).unwrap(),
                        &symbols,
                    )
                };
                assert_eq!(
                    result,
                    Err(format!("{kind}-unresolved: {name}")),
                    "{} without {omitted}",
                    case.file
                );
            }
        }
    }

    #[test]
    fn semantic_reader_matches_oracle_loads_and_refusals() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("oracle/corpus");
        let manifest: Manifest =
            serde_yaml::from_str(include_str!("../oracle/manifest.yaml")).unwrap();
        for case in manifest.corpus {
            let expected = case.category.as_deref();
            if expected.is_some_and(|c| manifest.categories[c].refusal == "structural") {
                continue;
            }
            let directory = if expected.is_some() {
                "invalid"
            } else {
                "valid"
            };
            let path = root.join(directory).join(&case.file);
            let mut symbols = crate::symbols::Symbols::default();
            for registration in &case.requires {
                let (kind, name) = registration.split_once(':').unwrap();
                symbols.register(kind, name);
            }
            let result = if case.format == "mavai-contract/1" {
                let paired = case
                    .services
                    .map(|s| crate::read(&root.join("valid").join(s), Document::Services).unwrap());
                crate::read(&path, Document::Contract)
                    .and_then(|data| crate::semantics::contract(&data, paired.as_ref(), &symbols))
            } else {
                crate::read(&path, Document::Services)
                    .and_then(|data| crate::semantics::services(&data, &symbols))
            };
            match (expected, result) {
                (None, Ok(())) => {}
                (Some(category), Err(error))
                    if error
                        .strip_prefix(&format!("{}: ", path.display()))
                        .unwrap_or(&error)
                        .split(':')
                        .next()
                        == Some(category) => {}
                (outcome, actual) => panic!("{}: expected {outcome:?}, got {actual:?}", case.file),
            }
        }
    }

    #[test]
    fn both_pinned_grammars_match_every_manifest_classification() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("oracle");
        let manifest: Manifest =
            serde_yaml::from_str(include_str!("../oracle/manifest.yaml")).unwrap();
        let mut seen = BTreeSet::new();
        for case in manifest.corpus {
            assert!(
                seen.insert(case.file.clone()),
                "duplicate manifest case {}",
                case.file
            );
            let document = match case.format.as_str() {
                "mavai-contract/1" => Document::Contract,
                "mavai-services/1" => Document::Services,
                other => panic!("unknown format {other}"),
            };
            let (directory, should_load) = match (case.outcome.as_str(), case.category) {
                ("loads", None) => ("valid", true),
                ("refused", Some(category)) => (
                    "invalid",
                    match manifest.categories[&category].refusal.as_str() {
                        "structural" => false,
                        "semantic" => true,
                        other => panic!("unknown refusal class {other}"),
                    },
                ),
                _ => panic!("invalid manifest entry {}", case.file),
            };
            let result =
                document.validate(&data(&root.join("corpus").join(directory).join(&case.file)));
            assert_eq!(result.is_ok(), should_load, "{}: {result:?}", case.file);
            if let Some(pair) = case.services {
                Document::Services
                    .validate(&data(&root.join("corpus/valid").join(&pair)))
                    .unwrap();
            }
        }
        let mut files = BTreeSet::new();
        for directory in ["valid", "invalid"] {
            for entry in std::fs::read_dir(root.join("corpus").join(directory)).unwrap() {
                let path = entry.unwrap().path();
                if path.extension().is_some_and(|ext| ext == "yaml") {
                    files.insert(path.file_name().unwrap().to_str().unwrap().to_owned());
                }
            }
        }
        assert_eq!(seen, files, "oracle corpus and manifest differ");
    }
}
