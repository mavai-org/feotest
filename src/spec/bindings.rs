//! Family v2 check assignments. Slots include deterministic checks and are
//! fixed by the declaration, independently of the judges reached at runtime.
use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JudgeSite {
    pub criterion: String,
    pub slot: usize,
    pub optional: bool,
    pub judge: String,
    pub fingerprint: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JudgeBindings {
    version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sites: Option<Vec<JudgeSite>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ineligible_reason: Option<String>,
}

impl JudgeBindings {
    #[must_use]
    pub fn declared(mut sites: Vec<JudgeSite>) -> Self {
        sites.sort_by(|a, b| (&a.criterion, a.slot).cmp(&(&b.criterion, b.slot)));
        Self {
            version: "check-judge/1".into(),
            sites: Some(sites),
            ineligible_reason: None,
        }
    }

    pub(crate) fn descriptive(reason: &str) -> Self {
        Self {
            version: "check-judge/1".into(),
            sites: None,
            ineligible_reason: Some(reason.into()),
        }
    }
}

static SCHEMA: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    let schema = serde_json::from_str(include_str!(
        "../../tests/conformance/interchange/mavai-baseline-2.schema.json"
    ))
    .expect("released schema");
    jsonschema::validator_for(&schema).expect("valid v2 schema")
});

// Enforce the JSON data model before conversion. Numeric YAML mapping keys
// must not be silently stringified and NaNs must not become nulls.
fn portable(value: &serde_yaml::Value) -> bool {
    use serde_yaml::Value as Yaml;
    match value {
        Yaml::Mapping(fields) => fields.iter().all(|(k, v)| k.is_string() && portable(v)),
        Yaml::Sequence(items) => items.iter().all(portable),
        Yaml::Number(n) => n.as_f64().is_some_and(f64::is_finite),
        Yaml::Tagged(_) => false,
        _ => true,
    }
}

pub(super) fn validate(header: &serde_yaml::Value) -> Result<(), String> {
    if !portable(header) {
        return Err("invalid-record".into());
    }
    let doc = serde_json::to_value(header).map_err(|e| e.to_string())?;
    if doc["judgeBindings"]
        .get("version")
        .is_some_and(|v| v != "check-judge/1")
    {
        return Err("unsupported-component".into());
    }
    SCHEMA
        .validate(&doc)
        .map_err(|e| format!("invalid-record at {}: {e}", e.instance_path()))?;
    let Some(sites) = doc["judgeBindings"]["sites"].as_array() else {
        return Ok(());
    };
    let mut instruments = std::collections::BTreeSet::new();
    let mut indexed = BTreeMap::new();
    for site in sites {
        let criterion = site["criterion"].as_str().ok_or("invalid-site")?;
        let slot = site["slot"].as_u64().ok_or("invalid-site")?;
        let key = (criterion, slot);
        if doc["criteria"].get(criterion).is_none()
            || indexed
                .last_key_value()
                .is_some_and(|(prev, _)| *prev >= key)
        {
            return Err("invalid-site".into());
        }
        indexed.insert(key, site);
        let name = format!("judge:{}", site["judge"].as_str().ok_or("invalid-site")?);
        if doc["covariateProfile"][&name] != site["fingerprint"] {
            return Err("instrument-conflict".into());
        }
        instruments.insert(name);
    }
    let profile = doc["covariateProfile"]
        .as_object()
        .ok_or("invalid-record")?;
    if profile.keys().filter(|k| k.starts_with("judge:")).count() != instruments.len() {
        return Err("instrument-conflict".into());
    }
    for (criterion, row) in doc["criteria"].as_object().ok_or("invalid-record")? {
        for group in row["judgeEvidence"].as_array().into_iter().flatten() {
            let slot = group["checkIndex"].as_u64().ok_or("evidence-conflict")?;
            let site: &Value = indexed
                .get(&(criterion.as_str(), slot))
                .ok_or("evidence-conflict")?;
            if site["judge"] != group["judge"] || site["fingerprint"] != group["fingerprint"] {
                return Err("evidence-conflict".into());
            }
        }
    }
    Ok(())
}
