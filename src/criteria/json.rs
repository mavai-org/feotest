//! Stock JSON view and RFC 9535 selectors for compiled contracts.
use super::json_selection::{evaluate, normalized, orders};
use crate::model::{ContractViolation, Outcome};
use bigdecimal::BigDecimal;
use serde_json::Value;
use serde_json_path::JsonPath;
use std::{any::Any, cmp::Ordering};
/// Parsed XML document returned by a registered or stock XML transformation.
pub type XmlDocument = sxd_document::Package;
use sxd_xpath::{Context, Factory, Value as XPathValue};

/// Parse one complete JSON response into a sample-scoped view.
///
/// # Errors
/// Returns the parser's reason for a malformed response.
pub fn parse(text: &str) -> Result<Value, ContractViolation> {
    serde_json::from_str(text).map_err(|error| ContractViolation::new("json", error.to_string()))
}

/// A scalar postcondition evaluated on each selected value.
pub enum Comparison {
    /// Numeric ordering against an exact decimal.
    Numeric {
        expected: BigDecimal,
        order: &'static [Ordering],
    },
    /// Full Unicode case fold and whitespace normalisation.
    Folded(String),
    /// Regex search.
    Matches(regex::Regex),
    /// Selection cardinality.
    Count(usize),
    /// Multiset equality.
    EqualsSet(Vec<Value>),
    /// Mathematical set equality on strict JSON values, ignoring repeated occurrences.
    DistinctSet(Vec<Value>),
    /// Set containment.
    ContainsSet(Vec<Value>),
    /// Required and tolerated members of a selection.
    Claim {
        required: Vec<Value>,
        optional: Vec<Value>,
        minimum: usize,
        refuse_extras: bool,
    },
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
    pub(super) fn check(&self, value: &Value) -> Result<bool, &'static str> {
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
            Self::Equals(_) | Self::Contains(_) | Self::OneOf(_) | Self::Matches(_) => {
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
                    Self::Matches(re) => re.is_match(text),
                    Self::OneOf(items) => items.contains(&text),
                    _ => unreachable!(),
                })
            }
            _ => unreachable!("selection operation handled before text projection"),
        }
    }

    /// Construct a decimal operation from a compiler-validated operand.
    #[must_use]
    pub fn numeric(label: &str, expected: BigDecimal) -> Self {
        Self::Numeric {
            order: orders(label),
            expected,
        }
    }
    /// Construct a normalised text comparison.
    #[must_use]
    pub fn folded(expected: &str) -> Self {
        Self::Folded(normalized(expected))
    }

    /// Evaluate a raw, stock or registered view. View types are checked per trial.
    /// # Panics
    /// The compiler must have validated a supplied path before emitting the call.
    pub fn on<V: Any>(
        self,
        path: Option<&'static str>,
        label: &'static str,
        registered: bool,
    ) -> impl Fn(&V) -> Outcome {
        let check = self.evaluator(path, label, registered, false);
        move |value| check(value).0
    }

    /// Evaluate the check and capture the same selection for bounded standings.
    pub fn observing<V: Any>(
        self,
        path: Option<&'static str>,
        label: &'static str,
        registered: bool,
    ) -> impl Fn(&V) -> (Outcome, Option<String>) {
        self.evaluator(path, label, registered, true)
    }

    fn evaluator<V: Any>(
        self,
        path: Option<&'static str>,
        label: &'static str,
        registered: bool,
        capture: bool,
    ) -> impl Fn(&V) -> (Outcome, Option<String>) {
        let json_path = path
            .filter(|p| p.starts_with('$'))
            .map(|p| JsonPath::parse(p).expect("validated JSONPath"));
        move |view| {
            let mut selected = None;
            let mut assess = |nodes: &[&Value]| {
                if capture {
                    let selection = if path.is_some() {
                        Value::Array(nodes.iter().map(|v| (*v).clone()).collect())
                    } else {
                        nodes.first().map_or(Value::Null, |v| (*v).clone())
                    };
                    selected = Some(super::evidence::excerpt(&crate::spec::identity::encode(
                        &selection,
                    )));
                }
                evaluate(&self, nodes, label)
            };
            let outcome = (|| {
                let value = view as &dyn Any;
                if let Some(selector) = &json_path {
                    let doc = value.downcast_ref::<Value>().ok_or_else(|| {
                        ContractViolation::new(label, "JSONPath requires a JSON view")
                    })?;
                    if registered && !(doc.is_object() || doc.is_array()) {
                        return Err(ContractViolation::new(
                            label,
                            "registered JSONPath view must return a mapping or sequence",
                        ));
                    }
                    return assess(&selector.query(doc).all());
                }
                if let Some(expr) = path {
                    let doc = value.downcast_ref::<XmlDocument>().ok_or_else(|| {
                        ContractViolation::new(label, "XPath requires a parsed XML view")
                    })?;
                    let xpath = Factory::new()
                        .build(expr)
                        .expect("validated XPath")
                        .expect("nonempty XPath");
                    let selection = xpath
                        .evaluate(&Context::new(), doc.as_document().root())
                        .map_err(|e| ContractViolation::new(label, e.to_string()))?;
                    let values = match selection {
                        XPathValue::Nodeset(ns) => ns
                            .document_order()
                            .into_iter()
                            .map(|n| Value::String(n.string_value()))
                            .collect(),
                        v => vec![Value::String(v.string())],
                    };
                    return assess(&values.iter().collect::<Vec<_>>());
                }
                if let Some(doc) = value.downcast_ref::<Value>() {
                    return assess(&[doc]);
                }
                if let Some(text) = value.downcast_ref::<String>() {
                    return assess(&[&Value::String(text.clone())]);
                }
                Err(ContractViolation::new(
                    label,
                    "expected a scalar text or JSON view",
                ))
            })();
            (outcome, selected)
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
            evaluate(&self, &nodes, label)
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

/// Parse a stock XML view for `XPath` selection.
/// # Errors
/// Returns a transform failure for malformed XML.
pub fn xml(text: &str) -> Result<XmlDocument, ContractViolation> {
    sxd_document::parser::parse(text).map_err(|e| ContractViolation::new("xml", e.to_string()))
}

/// Project a YAML core document to JSON, requiring string keys at every level.
/// # Errors
/// Rejects malformed, tagged, multi-document and non-projectable values.
pub fn yaml(text: &str) -> Result<Value, ContractViolation> {
    fn project(v: yaml_serde::Value) -> Result<Value, &'static str> {
        use yaml_serde::Value as Y;
        match v {
            Y::Mapping(map) => map
                .into_iter()
                .map(|(k, v)| {
                    Ok((
                        k.as_str().ok_or("expected a string key")?.to_owned(),
                        project(v)?,
                    ))
                })
                .collect::<Result<serde_json::Map<_, _>, _>>()
                .map(Value::Object),
            Y::Sequence(xs) => xs
                .into_iter()
                .map(project)
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array),
            Y::Tagged(_) => Err("non-core YAML tag"),
            Y::Number(n) => n
                .to_string()
                .parse()
                .map(Value::Number)
                .map_err(|_| "non-JSON number"),
            Y::String(s) => Ok(Value::String(s)),
            Y::Bool(b) => Ok(Value::Bool(b)),
            Y::Null => Ok(Value::Null),
        }
    }
    // Data-model deserialization erases some explicit tag URIs.
    let mut events = granit_parser::Parser::new_from_str(text).keep_tags(true);
    while let Some(event) = events.next_event() {
        let (event, _) = event.map_err(|e| ContractViolation::new("yaml", e.to_string()))?;
        if event.tag().is_some_and(granit_parser::Tag::is_custom) {
            return Err(ContractViolation::new("yaml", "non-core YAML tag"));
        }
    }
    let document =
        yaml_serde::from_str(text).map_err(|e| ContractViolation::new("yaml", e.to_string()))?;
    project(document).map_err(|e| ContractViolation::new("yaml", e))
}

/// Materialise a list of JSON operands encoded by the compiler.
/// # Panics
/// Panics if the supplied string is not a JSON array.
#[must_use]
pub fn literals(json: &str) -> Vec<Value> {
    serde_json::from_str(json).expect("compiler emitted JSON operands")
}

#[cfg(test)]
mod stock_tests {
    use super::*;
    use std::fmt::Write as _;
    #[test]
    fn yaml_core_and_refusals() {
        assert_eq!(
            yaml("q: no\na: &a [hello]\nb: *a").unwrap(),
            serde_json::json!({"q":"no","a":["hello"],"b":["hello"]})
        );
        let mut repeated = String::from("a0: &a0 [x]\n");
        for i in 1..18 {
            let prior = i - 1;
            writeln!(
                &mut repeated,
                "a{i}: &a{i} [*a{prior}, *a{prior}, *a{prior}, *a{prior}]"
            )
            .unwrap();
        }
        assert!(yaml(&repeated).is_err());
        for bad in [
            "q: 1\nq: 2",
            "---\na\n---\nb",
            "q: !other value",
            "q: !!timestamp 2026-01-01",
            "17: value",
            "x: .nan",
        ] {
            assert!(yaml(bad).is_err(), "{bad}");
        }
    }
}

/// Select one judge subject per trial. A multi-match path sends one array.
///
/// # Panics
/// Panics for a selector which has not passed compiler validation.
pub fn judge_subject<V: Any>(
    path: Option<&str>,
    registered: bool,
) -> impl Fn(&V) -> Result<String, ContractViolation> + use<V> {
    let json_path = path
        .filter(|p| p.starts_with('$'))
        .map(JsonPath::parse)
        .transpose()
        .expect("validated JSONPath");
    let xpath = path.filter(|p| !p.starts_with('$')).map(str::to_owned);
    move |view| {
        let view = view as &dyn Any;
        let selected = if let Some(expr) = &xpath {
            let doc = view
                .downcast_ref::<XmlDocument>()
                .ok_or_else(|| ContractViolation::new("judge", "XPath needs XML"))?;
            let expression = Factory::new()
                .build(expr)
                .expect("validated XPath")
                .expect("nonempty XPath");
            match expression
                .evaluate(&Context::new(), doc.as_document().root())
                .map_err(|e| ContractViolation::new("judge", e.to_string()))?
            {
                XPathValue::Nodeset(nodes) => nodes
                    .document_order()
                    .into_iter()
                    .map(|n| Value::String(n.string_value()))
                    .collect(),
                value => vec![Value::String(value.string())],
            }
        } else if let Some(doc) = view.downcast_ref::<Value>() {
            if registered && json_path.is_some() && !(doc.is_object() || doc.is_array()) {
                return Err(ContractViolation::new(
                    "judge",
                    "registered JSONPath view must return a mapping or sequence",
                ));
            }
            json_path.as_ref().map_or_else(
                || vec![doc.clone()],
                |p| p.query(doc).all().into_iter().cloned().collect(),
            )
        } else if let Some(text) = view
            .downcast_ref::<String>()
            .filter(|_| json_path.is_none())
        {
            return Ok(text.clone());
        } else {
            return Err(ContractViolation::new(
                "judge",
                "selection needs a compatible view",
            ));
        };
        Ok(match selected.as_slice() {
            [Value::String(text)] => text.clone(),
            [value] => value.to_string(),
            values => serde_json::to_string(values).expect("JSON values serialise"),
        })
    }
}
