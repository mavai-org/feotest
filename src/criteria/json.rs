//! Stock JSON view and RFC 9535 selectors for compiled contracts.
use crate::model::{ContractViolation, Outcome};
use serde_json::Value;
use serde_json_path::JsonPath;

/// Parse one complete JSON response into a sample-scoped view.
///
/// # Errors
/// Returns the parser's reason for a malformed response.
pub fn parse(text: &str) -> Result<Value, ContractViolation> {
    serde_json::from_str(text).map_err(|error| ContractViolation::new("json", error.to_string()))
}

/// A scalar postcondition evaluated on each selected value.
pub enum Comparison {
    /// Strict JSON boolean identity.
    Boolean(bool),
    /// Null or absent.
    Null,
    /// Compare scalar text.
    Equals(&'static str),
    /// Compare a JSON string by its content.
    NotEquals(&'static str),
    /// Search the scalar's text.
    Contains(&'static str),
    /// Accept one of the given scalar texts.
    OneOf(&'static [&'static str]),
}

impl Comparison {
    fn check(&self, value: &Value) -> Result<bool, &'static str> {
        match self {
            Self::Boolean(expected) => value
                .as_bool()
                .map(|v| v == *expected)
                .ok_or("expected a JSON boolean"),
            Self::Null => Ok(value.is_null()),
            Self::NotEquals(expected) => value
                .as_str()
                .map(|v| v != *expected)
                .ok_or("expected a JSON string"),
            Self::Equals(_) | Self::Contains(_) | Self::OneOf(_) => {
                let rendered;
                let text = match value {
                    Value::String(text) => text.as_str(),
                    Value::Bool(_) | Value::Number(_) | Value::Null => {
                        rendered = value.to_string();
                        &rendered
                    }
                    _ => return Err("expected a scalar selection"),
                };
                Ok(match self {
                    Self::Equals(s) => text == *s,
                    Self::Contains(s) => text.contains(s),
                    Self::OneOf(items) => items.contains(&text),
                    _ => unreachable!(),
                })
            }
        }
    }

    /// Compile a path once for this check. A missing path checks the entire view.
    ///
    /// # Errors
    /// Returns the RFC 9535 syntax error for an invalid selector.
    pub fn selecting(
        self,
        path: Option<&str>,
        label: &'static str,
    ) -> Result<impl Fn(&Value) -> Outcome, serde_json_path::ParseError> {
        let selector = path.map(JsonPath::parse).transpose()?;
        Ok(move |document: &Value| {
            let nodes = selector
                .as_ref()
                .map_or_else(|| vec![document], |p| p.query(document).all());
            if nodes.is_empty() && !matches!(self, Self::Null) {
                return Err(ContractViolation::new(label, "path selected nothing"));
            }
            for node in nodes {
                match self.check(node) {
                    Ok(true) => (),
                    Ok(false) => {
                        return Err(ContractViolation::new(
                            label,
                            "selected value did not match",
                        ));
                    }
                    Err(reason) => return Err(ContractViolation::new(label, reason)),
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn selection_distinguishes_null_absence_non_scalar_and_empty_text() {
        let doc = json!({"values":[true, "true"], "nil":null, "object":{}, "text":""});
        let passes =
            |op: Comparison, path: &str| op.selecting(Some(path), "test").unwrap()(&doc).is_ok();
        assert!(passes(Comparison::Equals("true"), "$.values[*]"));
        assert!(!passes(Comparison::Boolean(true), "$.values[*]"));
        assert!(!passes(Comparison::NotEquals("x"), "$.values[*]"));
        assert!(passes(Comparison::Null, "$.nil"));
        assert!(passes(Comparison::Null, "$.absent"));
        assert!(!passes(Comparison::Contains(""), "$.absent"));
        assert!(!passes(Comparison::Contains(""), "$.object"));
        assert!(passes(Comparison::OneOf(&[""]), "$.text"));
    }
}
