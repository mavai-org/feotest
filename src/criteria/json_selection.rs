//! Deterministic comparisons on a selected sequence of JSON-model values.
use super::json::Comparison;
use crate::model::{ContractViolation, Outcome};
use bigdecimal::BigDecimal;
use serde_json::Value;
use std::cmp::Ordering;
use unicode_casefold::UnicodeCaseFold;

pub(super) fn normalized(text: &str) -> String {
    text.case_fold()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn decimal(value: &Value) -> Option<BigDecimal> {
    match value {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.to_string().parse().ok(),
        _ => None,
    }
}

fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(_), Value::Number(_)) => decimal(a) == decimal(b),
        (Value::Array(xs), Value::Array(ys)) => {
            xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| equal(x, y))
        }
        (Value::Object(xs), Value::Object(ys)) => {
            xs.len() == ys.len()
                && xs
                    .iter()
                    .all(|(k, x)| ys.get(k).is_some_and(|y| equal(x, y)))
        }
        _ => a == b,
    }
}

pub(super) fn evaluate(op: &Comparison, nodes: &[&Value], label: &str) -> Outcome {
    let fail = |reason: &str| ContractViolation::new(label, reason);
    let pass = match op {
        Comparison::Count(n) => nodes.len() == *n,
        Comparison::ContainsSet(expected) => {
            expected.iter().all(|e| nodes.iter().any(|x| equal(e, x)))
        }
        Comparison::DistinctSet(expected) => {
            expected.iter().all(|e| nodes.iter().any(|x| equal(e, x)))
                && nodes.iter().all(|x| expected.iter().any(|e| equal(e, x)))
        }
        Comparison::EqualsSet(expected) => {
            let mut remaining = nodes.to_vec();
            expected.len() == nodes.len()
                && expected.iter().all(|e| {
                    remaining.iter().position(|x| equal(e, x)).is_some_and(|i| {
                        remaining.swap_remove(i);
                        true
                    })
                })
        }
        Comparison::Claim {
            required,
            optional,
            minimum,
            refuse_extras,
        } => {
            let has = |e: &Value| nodes.iter().any(|x| equal(e, x));
            let missing: Vec<_> = required.iter().filter(|e| !has(e)).collect();
            let present = optional.iter().filter(|e| has(e)).count();
            let extras: Vec<_> = nodes
                .iter()
                .copied()
                .filter(|x| !required.iter().chain(optional).any(|e| equal(e, x)))
                .collect();
            if !missing.is_empty() || present < *minimum || (*refuse_extras && !extras.is_empty()) {
                return Err(fail(&format!(
                    "missing required: {:?}; optional present: {present}/{minimum}; extras: {:?}",
                    &missing[..missing.len().min(4)],
                    &extras[..extras.len().min(4)]
                )));
            }
            true
        }
        _ => {
            if nodes.is_empty() && !matches!(op, Comparison::Null) {
                return Err(fail("path selected nothing"));
            }
            for &v in nodes {
                let matched = match op {
                    Comparison::Numeric { expected, order } => {
                        let actual = decimal(v).ok_or_else(|| fail("expected a decimal number"))?;
                        order.contains(&actual.cmp(expected))
                    }
                    Comparison::Folded(s) => {
                        normalized(v.as_str().ok_or_else(|| fail("expected a JSON string"))?) == *s
                    }
                    _ => op.check(v).map_err(fail)?,
                };
                if !matched {
                    return Err(fail("selected value did not match"));
                }
            }
            true
        }
    };
    if pass {
        Ok(())
    } else {
        Err(fail("selection did not match"))
    }
}

pub(super) fn orders(label: &str) -> &'static [Ordering] {
    use Ordering::{Equal, Greater, Less};
    match label {
        "eq" => &[Equal],
        "ne" => &[Less, Greater],
        "lt" => &[Less],
        "le" => &[Less, Equal],
        "gt" => &[Greater],
        "ge" => &[Greater, Equal],
        _ => unreachable!("validated numeric form"),
    }
}
