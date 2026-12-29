//! Lower validated comparison operands to typed constructor expressions.
use serde_json::Value;
use syn::parse_quote;

pub(super) const FORMS: &[&str] = &[
    "matches",
    "equals-ci",
    "eq",
    "ne",
    "lt",
    "le",
    "gt",
    "ge",
    "count-equals",
    "contains-set",
    "equals-set",
    "set-of",
];

fn literals(values: &[Value]) -> syn::Expr {
    let json = serde_json::to_string(values).expect("JSON literals");
    parse_quote!(::feotest::criteria::json::literals(#json))
}

pub(super) fn bind(form: &Value, bound: bool) -> Result<Option<(&'static str, syn::Expr)>, String> {
    let Some((&label, v)) = FORMS.iter().find_map(|key| form.get(key).map(|v| (key, v))) else {
        return Ok(None);
    };
    let expr = match label {
        "matches" => {
            let pattern = v.as_str().ok_or("expected a regex string")?;
            regex::Regex::new(pattern).map_err(|e| e.to_string())?;
            parse_quote!(::feotest::criteria::json::Comparison::Matches(#pattern.parse().expect("validated regex")))
        }
        "equals-ci" => {
            let text = v.as_str().ok_or("expected a string")?;
            parse_quote!(::feotest::criteria::json::Comparison::folded(#text))
        }
        "count-equals" => {
            let n = usize::try_from(v.as_u64().ok_or("expected a count")?)
                .map_err(|e| e.to_string())?;
            parse_quote!(::feotest::criteria::json::Comparison::Count(#n))
        }
        "contains-set" | "equals-set" => {
            let list = literals(v.as_array().ok_or("expected a list")?);
            if label == "contains-set" {
                parse_quote!(::feotest::criteria::json::Comparison::ContainsSet(#list))
            } else if bound {
                parse_quote!(::feotest::criteria::json::Comparison::DistinctSet(#list))
            } else {
                parse_quote!(::feotest::criteria::json::Comparison::EqualsSet(#list))
            }
        }
        "set-of" => {
            let required = crate::semantics::unique_members(v, "required");
            let optional = crate::semantics::unique_members(v, "optional");
            let minimum = crate::semantics::minimum(v, optional.len())?;
            let refuse = v["refuse-extras"].as_bool().unwrap_or(true);
            let required = literals(&required);
            let optional = literals(&optional);
            parse_quote!(::feotest::criteria::json::Comparison::Claim {required:#required,optional:#optional,minimum:#minimum,refuse_extras:#refuse})
        }
        _ => {
            let text = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
            text.parse::<bigdecimal::BigDecimal>()
                .map_err(|e| e.to_string())?;
            parse_quote!(::feotest::criteria::json::Comparison::numeric(#label,#text.parse().expect("validated decimal")))
        }
    };
    Ok(Some((label, expr)))
}
