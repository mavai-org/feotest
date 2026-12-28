//! Resolve criterion operands to a per-check table before typed Rust lowering.
use serde_yaml::Value;
use std::collections::BTreeMap;

/// Keys are declaration origins, shared with the checked program's check identities.
pub type Tables = BTreeMap<String, BoundOperand>;
pub struct BoundOperand {
    pub operator: String,
    pub values: Vec<serde_json::Value>,
}

pub fn resolve(
    contract: &Value,
    mut read_rubric: impl FnMut(&mut Value) -> Result<(), String>,
) -> Result<Tables, String> {
    let inputs = contract["inputs"].as_sequence().expect("validated inputs");
    let mut tables = Tables::new();
    for (index, criterion) in contract["criteria"]
        .as_sequence()
        .expect("validated criteria")
        .iter()
        .enumerate()
    {
        let origin = format!("criteria/{index}");
        let name = criterion["name"].as_str().unwrap_or(&origin);
        let forms = std::iter::once((origin.clone(), criterion)).chain(
            criterion["postconditions"]
                .as_sequence()
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(i, f)| (format!("{origin}/postconditions/{i}"), f)),
        );
        for (address, form) in forms {
            if let Some(bound) = bind_form(form, name, inputs, &mut read_rubric)? {
                tables.insert(address, bound);
            }
        }
    }
    Ok(tables)
}

fn bind_form(
    form: &Value,
    criterion: &str,
    inputs: &[Value],
    read_rubric: &mut impl FnMut(&mut Value) -> Result<(), String>,
) -> Result<Option<BoundOperand>, String> {
    for (key, operand) in form.as_mapping().expect("validated check") {
        let Some(binding) = operand.get("from-input").and_then(Value::as_str) else {
            continue;
        };
        let op = key.as_str().expect("validated operator");
        let mut resolved = Vec::with_capacity(inputs.len());
        for (i, input) in inputs.iter().enumerate() {
            let context =
                format!("inputs[{i}] criterion {criterion:?} {op} from-input {binding:?}");
            let value = input["values"]
                .get(binding)
                .ok_or_else(|| format!("binding-missing: {context}"))?;
            let mut json = serde_json::to_value(value)
                .map_err(|e| format!("binding-invalid: {context}: {e}"))?;
            crate::grammar::literal_operand(op, &json)
                .and_then(|()| crate::semantics::literal_operand(op, &json))
                .map_err(|e| format!("binding-invalid: {context}: {e}"))?;
            if op == "rubric" {
                let mut text = value.clone();
                read_rubric(&mut text).map_err(|e| format!("binding-invalid: {context}: {e}"))?;
                json =
                    serde_json::Value::String(text.as_str().expect("resolved rubric").to_owned());
            }
            resolved.push(json);
        }
        return Ok(Some(BoundOperand {
            operator: op.into(),
            values: resolved,
        }));
    }
    Ok(None)
}
