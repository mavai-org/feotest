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
    pub intent: Option<String>,
    pub criteria: Vec<serde_json::Value>,
    #[serde(default)]
    pub transforms: std::collections::BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum Input {
    Expected {
        input: serde_json::Value,
        expected: Forms,
    },
    Plain(serde_json::Value),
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
