//! Source syntax for the supported contract and services declarations.
use serde::Deserialize;
use serde_yaml::Value;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    pub format: String,
    #[serde(rename = "contract")]
    pub id: String,
    pub service: String,
    pub inputs: Vec<Input>,
    #[serde(skip)]
    pub operands: crate::operands::Tables,
    pub confidence: Option<f64>,
    pub latency: Option<Latency>,
    pub intent: Option<String>,
    pub criteria: Vec<serde_json::Value>,
    #[serde(default)]
    pub transforms: std::collections::BTreeMap<String, String>,
}

/// The grammar and semantic passes have already checked the two exclusive shapes.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Latency {
    pub empirical: Option<Vec<String>>,
    pub p50: Option<u64>,
    pub p90: Option<u64>,
    pub p95: Option<u64>,
    pub p99: Option<u64>,
    pub confidence: Option<f64>,
    pub threshold_origin: Option<String>,
    pub contract_ref: Option<String>,
}

#[derive(Deserialize)]
#[serde(from = "serde_json::Value")]
pub struct Input {
    pub value: serde_json::Value,
    pub expected: Option<Forms>,
}
impl From<serde_json::Value> for Input {
    fn from(mut value: serde_json::Value) -> Self {
        let expected = value
            .as_object_mut()
            .and_then(|m| m.remove("expected"))
            .map(|f| serde_json::from_value(f).expect("validated expected forms"));
        if value.get("response").is_none() && value.get("input").is_some() {
            value = value["input"].take();
        }
        Self { value, expected }
    }
}
#[derive(Deserialize)]
#[serde(untagged)]
pub enum Forms {
    Many(Vec<serde_json::Value>),
    One(serde_json::Value),
}
impl Forms {
    pub fn iter(&self) -> std::slice::Iter<'_, serde_json::Value> {
        match self {
            Self::Many(items) => items.iter(),
            Self::One(item) => std::slice::from_ref(item).iter(),
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Services {
    pub format: String,
    pub services: std::collections::BTreeMap<String, Definition>,
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    #[serde(rename = "type")]
    pub kind: String,
    pub configuration: Value,
    pub budget: Option<crate::analysis::controls::Budget>,
    #[serde(default)]
    pub optimizations: Vec<serde_json::Value>,
    #[serde(default)]
    pub explorations: Vec<serde_yaml::Mapping>,
}

#[cfg(test)]
pub fn parse<T: serde::de::DeserializeOwned>(source: &str) -> Result<T, serde_yaml::Error> {
    // Resolve YAML scalars before checking the source grammar. In particular,
    // a numeric or boolean scalar cannot silently become a string literal.
    serde_yaml::from_value(serde_yaml::from_str(source)?)
}
