//! Canonical whole-contract identity of a bound assessment.
use crate::syntax::Contract;
use bigdecimal::BigDecimal;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const KEY: &str = "mavai:assessment/1";

pub(super) fn checks(
    contract: &Contract,
    criteria: &super::criteria::Criteria,
) -> Option<Vec<Vec<Value>>> {
    if contract.operands.is_empty() {
        return None;
    }
    let mut rows: Vec<_> = criteria.rows.iter().enumerate().collect();
    rows.sort_by_key(|(_, row)| &row.name);
    Some(
        (0..contract.inputs.len())
            .map(|index| {
                let mut checks = Vec::new();
                for (i, row) in &rows {
                    for (ordinal, check) in row
                        .checks
                        .iter()
                        .filter(|c| c.input.is_none_or(|input| input == index))
                        .enumerate()
                    {
                        let descriptor = &check.descriptor;
                        let operand = contract
                            .operands
                            .get(&check.origin)
                            .map_or(&descriptor.literal, |table| &table.values[index]);
                        checks.push(json!([
                            row.name,
                            ordinal,
                            check.op.label(),
                            descriptor.view,
                            descriptor.path,
                            descriptor.judge,
                            check.optional,
                            contract.criteria[*i]["optional-slack"],
                            normalized(check.op.label(), operand)
                        ]));
                    }
                }
                checks
            })
            .collect(),
    )
}
pub(super) struct Descriptor {
    view: String,
    path: Value,
    judge: Value,
    literal: Value,
}
impl Descriptor {
    pub fn new(form: &Value, operator: &str, default: Option<&str>) -> Self {
        let path = &form["path"];
        let view = form["in"]
            .as_str()
            .or_else(|| path.as_str().and(default))
            .unwrap_or("raw");
        Self {
            view: view.into(),
            path: path.clone(),
            judge: form["judge"].clone(),
            literal: form[if operator == "judge" {
                "rubric"
            } else {
                operator
            }]
            .clone(),
        }
    }
}

pub(super) fn bounded(text: &str) -> String {
    if text.chars().nth(256).is_none() {
        text.to_owned()
    } else {
        text.chars().take(255).chain(['…']).collect()
    }
}
fn decimal(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
        .parse::<BigDecimal>()
        .expect("validated number")
        .normalized()
        .to_plain_string()
}
fn unique(mut values: Vec<Value>) -> Value {
    values.sort_by_cached_key(encode);
    values.dedup();
    Value::Array(values)
}
fn set(entries: &[Value]) -> Value {
    unique(
        entries
            .iter()
            .map(|v| match v {
                Value::Null => json!(["null", null]),
                Value::Bool(_) => json!(["boolean", v]),
                Value::Number(_) => json!(["number", decimal(v)]),
                _ => json!(["string", v]),
            })
            .collect(),
    )
}
fn normalized(op: &str, value: &Value) -> Value {
    match op {
        "eq" | "ne" | "lt" | "le" | "gt" | "ge" => json!(decimal(value)),
        "one-of" => unique(value.as_array().expect("alternatives").clone()),
        "equals-set" | "contains-set" => set(value.as_array().expect("members")),
        "set-of" => {
            let required = set(&crate::semantics::unique_members(value, "required"));
            let optional = set(&crate::semantics::unique_members(value, "optional"));
            let minimum = crate::semantics::minimum(
                value,
                optional.as_array().expect("optional array").len(),
            )
            .expect("validated minimum");
            json!([
                required,
                optional,
                minimum,
                value["refuse-extras"].as_bool().unwrap_or(true)
            ])
        }
        _ => value.clone(),
    }
}
pub(super) fn digest(inputs: &[Value], checks: Vec<Vec<Value>>) -> String {
    let mut entries: Vec<_> = inputs
        .iter()
        .zip(checks)
        .map(|(input, checks)| json!([input, checks]))
        .collect();
    entries.sort_by_cached_key(encode);
    format!(
        "{:x}",
        Sha256::digest(encode(&json!([KEY, entries])).as_bytes())
    )
}
pub(super) fn encode(v: &Value) -> String {
    match v {
        Value::Array(xs) => format!("[{}]", xs.iter().map(encode).collect::<Vec<_>>().join(", ")),
        Value::Object(fields) => format!(
            "{{{}}}",
            fields
                .iter()
                .map(|(k, v)| format!(
                    "{}: {}",
                    serde_json::to_string(k).expect("string"),
                    encode(v)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Number(n) if n.is_f64() => {
            let value = n.as_f64().expect("float");
            let scientific = format!("{value:e}");
            let (mantissa, power) = scientific.split_once('e').expect("scientific notation");
            let power: i32 = power.parse().expect("decimal exponent");
            if (-4..16).contains(&power) {
                n.to_string()
            } else {
                format!("{mantissa}e{power:+03}")
            }
        }
        _ => v.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn published_identity_vectors_use_resolved_operands() {
        let examples: Value =
            serde_json::from_str(include_str!("../../oracle/corpus/bindings/identity.json"))
                .unwrap();
        let root =
            std::env::temp_dir().join(format!("feotest-assessment-vectors-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        for example in examples["vectors"].as_array().unwrap() {
            let file = example["rubricFile"].as_str();
            let (source, key) = if file.is_some() {
                (
                    include_str!("../../oracle/corpus/valid/contract-bound-visitor.yaml"),
                    "reference-answer",
                )
            } else {
                (
                    include_str!("../../oracle/corpus/valid/contract-bound-passages.yaml"),
                    "passage-ids",
                )
            };
            let mut declaration: Value = serde_yaml::from_str(source).unwrap();
            declaration["inputs"] = example["resolvedEntries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| {
                    let operand = file.map_or_else(
                        || entry[1].clone(),
                        |name| {
                            std::fs::write(root.join(name), entry[1].as_str().unwrap()).unwrap();
                            json!({"file":name})
                        },
                    );
                    json!({"input":entry[0],"values":{key:operand,"unused":example["unused"]}})
                })
                .collect();
            let mut yaml = serde_yaml::to_value(declaration).unwrap();
            let operands =
                crate::resources::resolve(&root.join("contract.yaml"), &mut yaml, true).unwrap();
            let mut declaration: Contract = serde_yaml::from_value(yaml).unwrap();
            declaration.operands = operands;
            let criteria = super::super::criteria::Criteria::bind(&declaration, &[])
                .unwrap_or_else(|_| panic!("fixture is valid"));
            let inputs = declaration
                .inputs
                .iter()
                .map(|i| i.value.clone())
                .collect::<Vec<_>>();
            assert_eq!(
                digest(&inputs, checks(&declaration, &criteria).unwrap()),
                example["digest"],
                "{}",
                example["name"]
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
