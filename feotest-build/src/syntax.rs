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
    pub inputs: Vec<String>,
    pub criteria: [Criterion; 1],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Criterion {
    #[serde(default = "criterion_name")]
    pub name: String,
    pub threshold: f64,
    pub contains: String,
}

fn criterion_name() -> String {
    "criterion-1-contains".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Services {
    pub format: String,
    pub services: std::collections::BTreeMap<String, Definition>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    #[serde(rename = "type")]
    pub kind: String,
    pub configuration: Value,
    #[serde(default)]
    pub explorations: Vec<serde_yaml::Mapping>,
}

#[cfg(test)]
pub fn parse<T: serde::de::DeserializeOwned>(source: &str) -> Result<T, serde_yaml::Error> {
    // Resolve YAML scalars before checking the source grammar. In particular,
    // a numeric or boolean scalar cannot silently become a string literal.
    serde_yaml::from_value(serde_yaml::from_str(source)?)
}
