//! Resolve deterministic postconditions into a typed program before Rust emission.
use super::Diagnostic;
use crate::{bindings::Binding, syntax};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) struct Criteria {
    pub views: Vec<(syn::Ident, syn::Expr)>,
    pub rows: Vec<Row>,
}
pub(super) struct Row {
    pub name: String,
    pub target: Target,
    pub checks: Vec<Check>,
    pub slack: Option<Slack>,
}
pub(super) enum Target {
    Rate(f64),
    Empirical,
    Zero,
}
pub(super) enum Slack {
    Count(u64),
    Percent(String),
}
pub(super) struct Check {
    pub op: Op,
    pub origin: String,
    pub input: Option<usize>,
    pub optional: bool,
    pub view: Option<syn::Ident>,
    selected_view: bool,
    registered: bool,
    selector: Option<String>,
}
pub(super) enum Op {
    Contains(String),
    Equals(String),
    NotEquals(String),
    OneOf(Vec<String>),
    Custom(syn::Path),
    Parses,
    Boolean(bool),
    Null,
    Comparison(&'static str, syn::Expr),
}

fn diagnostic(msg: impl Into<String>) -> Diagnostic {
    Diagnostic::Contract(msg.into())
}
fn extension(
    bindings: &[Binding<'_>],
    namespace: &str,
    name: &str,
) -> Result<syn::Path, Diagnostic> {
    let binding = bindings
        .iter()
        .find(|b| b.namespace == namespace && b.name == name)
        .ok_or_else(|| diagnostic(format!("{namespace}-unresolved: {name}")))?;
    syn::parse_str(binding.path)
        .map_err(|e| Diagnostic::Registration(format!("{namespace} {name}: {e}")))
}
impl Op {
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Contains(_) => "contains",
            Self::Equals(_) => "equals",
            Self::NotEquals(_) => "not-equals",
            Self::OneOf(_) => "one-of",
            Self::Custom(_) => "satisfies",
            Self::Parses => "parses",
            Self::Boolean(_) => "is",
            Self::Null => "is-null",
            Self::Comparison(label, _) => label,
        }
    }
}
struct View {
    id: syn::Ident,
    stock: bool,
}
type Views = BTreeMap<String, View>;

fn default_view<'a>(source: &'a Value, views: &'a Views) -> Option<&'a str> {
    let sole_view = views
        .first_key_value()
        .filter(|_| views.len() == 1)
        .map(|(name, _)| name.as_str());
    crate::semantics::default_view(source, sole_view)
}

fn check(
    form: &Value,
    origin: String,
    input: Option<usize>,
    views: &Views,
    default: Option<&str>,
    bindings: &[Binding<'_>],
) -> Result<Check, Diagnostic> {
    let required_text = |k: &str| {
        form[k]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| diagnostic(format!("{origin}.{k}: expected text")))
    };
    for key in form
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, _)| k.as_str())
    {
        if !super::comparison::FORMS.contains(&key)
            && !matches!(
                key,
                "contains"
                    | "equals"
                    | "not-equals"
                    | "one-of"
                    | "satisfies"
                    | "parses"
                    | "in"
                    | "path"
                    | "is"
                    | "is-null"
                    | "optional"
            )
        {
            return Err(diagnostic(format!("{origin}.{key}: lowering unavailable")));
        }
    }
    let op = if form.get("contains").is_some() {
        Op::Contains(required_text("contains")?)
    } else if form.get("not-equals").is_some() {
        Op::NotEquals(required_text("not-equals")?)
    } else if form.get("equals").is_some() {
        Op::Equals(required_text("equals")?)
    } else if form.get("one-of").is_some() {
        Op::OneOf(
            serde_json::from_value(form["one-of"].clone())
                .map_err(|_| diagnostic(format!("{origin}.one-of: expected text alternatives")))?,
        )
    } else if let Some((label, expr)) = super::comparison::bind(form).map_err(diagnostic)? {
        Op::Comparison(label, expr)
    } else if let Some(expected) = form["is"].as_bool() {
        Op::Boolean(expected)
    } else if form["is-null"] == true {
        Op::Null
    } else if let Some(name) = form["satisfies"].as_str() {
        Op::Custom(extension(bindings, "check", name)?)
    } else if form.get("parses").is_some() {
        Op::Parses
    } else {
        return Err(diagnostic(format!(
            "{origin}: unsupported deterministic form {form}"
        )));
    };
    let selector = form["path"].as_str();
    let wire = form["parses"]
        .as_str()
        .or_else(|| form["in"].as_str())
        .or_else(|| selector.and(default))
        .unwrap_or("raw");
    let view = if wire == "raw" {
        None
    } else {
        Some(
            views
                .get(wire)
                .ok_or_else(|| diagnostic(format!("view-undeclared: {wire}")))?,
        )
    };
    let stock = view.is_some_and(|v| v.stock);
    if selector.is_some() && matches!(op, Op::Custom(_) | Op::Parses) {
        return Err(diagnostic(format!(
            "{origin}.path: selection lowering required for this subject or form"
        )));
    }
    Ok(Check {
        op,
        origin,
        input,
        selected_view: view.is_some(),
        registered: view.is_some() && !stock,
        selector: selector.map(str::to_owned),
        view: view.map(|v| v.id.clone()),
        optional: form["optional"].as_bool().unwrap_or(false),
    })
}
impl Criteria {
    pub fn bind(contract: &syntax::Contract, bindings: &[Binding<'_>]) -> Result<Self, Diagnostic> {
        let mut views = Vec::new();
        let mut names = Views::new();
        for (i, (wire, transform)) in contract.transforms.iter().enumerate() {
            let id = syn::parse_str::<syn::Ident>(&format!("view_{i}"))
                .expect("generated view identifier");
            let stock = matches!(transform.as_str(), "json" | "xml" | "yaml");
            let transform = if stock {
                let parser: syn::Ident = syn::parse_str(if transform == "json" {
                    "parse"
                } else {
                    transform
                })
                .expect("stock parser");
                syn::parse_quote!(
                    |text: &::std::string::String| ::feotest::criteria::json::#parser(text)
                )
            } else {
                let path = extension(bindings, "transform", transform)?;
                syn::parse_quote!(#path)
            };
            views.push((id.clone(), transform));
            names.insert(wire.clone(), View { id, stock });
        }
        let mut rows = Vec::new();
        for (i, source) in contract.criteria.iter().enumerate() {
            let mut row = Row::bind(i, source, &names, bindings)?;
            for (ordinal, input) in contract.inputs.iter().enumerate() {
                if let syntax::Input::Expected { expected, .. } = input {
                    if contract.criteria.len() != 1 {
                        return Err(diagnostic("expected-requires-single-criterion"));
                    }
                    for (j, form) in expected.iter().enumerate() {
                        row.checks.push(check(
                            form,
                            format!("inputs/{ordinal}/expected/{j}"),
                            Some(ordinal),
                            &names,
                            default_view(source, &names),
                            bindings,
                        )?);
                    }
                }
            }
            rows.push(row);
        }
        if rows.is_empty() {
            return Err(diagnostic("empty criteria"));
        }
        let mut unique = std::collections::BTreeSet::new();
        if rows.iter().any(|r| !unique.insert(&r.name)) {
            return Err(diagnostic("criterion names must be unique"));
        }
        views.retain(|(id, _)| {
            rows.iter()
                .flat_map(|row| &row.checks)
                .any(|check| check.view.as_ref() == Some(id))
        });
        Ok(Self { views, rows })
    }
}
impl Row {
    fn bind(
        index: usize,
        source: &Value,
        views: &Views,
        bindings: &[Binding<'_>],
    ) -> Result<Self, Diagnostic> {
        let origin = format!("criteria/{index}");
        let target = if source["zero-failures"] == true {
            Target::Zero
        } else if let Some(t) = source.get("threshold") {
            let rate = t
                .as_f64()
                .filter(|n| *n > 0.0 && *n < 1.0)
                .ok_or_else(|| diagnostic("threshold must be strictly between zero and one"))?;
            Target::Rate(rate)
        } else {
            Target::Empirical
        };
        let slack = if let Some(v) = source.get("optional-slack") {
            if let Some(n) = v.as_u64() {
                Some(Slack::Count(n))
            } else {
                Some(Slack::Percent(
                    v.as_str()
                        .ok_or_else(|| diagnostic("optional-slack: expected a percentage"))?
                        .to_owned(),
                ))
            }
        } else {
            None
        };
        let mut direct = source.clone();
        let fields = direct
            .as_object_mut()
            .ok_or_else(|| diagnostic("criterion must be an object"))?;
        for key in [
            "name",
            "threshold",
            "zero-failures",
            "optional-slack",
            "postconditions",
        ] {
            fields.remove(key);
        }
        let mut checks = Vec::new();
        if fields.contains_key("optional") {
            return Err(diagnostic("optional belongs to a postcondition entry"));
        }
        if !fields.is_empty() {
            checks.push(check(
                &direct,
                origin.clone(),
                None,
                views,
                default_view(source, views),
                bindings,
            )?);
        }
        for (j, form) in source["postconditions"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            checks.push(check(
                form,
                format!("{origin}/postconditions/{j}"),
                None,
                views,
                default_view(source, views),
                bindings,
            )?);
        }
        let first = checks.first().ok_or_else(|| {
            diagnostic(format!("{origin}: criterion has no deterministic checks"))
        })?;
        let name = source["name"].as_str().map_or_else(
            || format!("criterion-{}-{}", index + 1, first.op.label()),
            str::to_owned,
        );
        if name.is_empty() {
            return Err(diagnostic("criterion name must be non-empty"));
        }
        Ok(Self {
            name,
            target,
            checks,
            slack,
        })
    }
}

impl Criteria {
    pub fn rust(&self) -> syn::Expr {
        let views = self
            .views
            .iter()
            .map(|(id, transform)| -> syn::Stmt {
                syn::parse_quote!(let #id = ::feotest::criteria::SharedView::new(#transform);)
            })
            .collect::<Vec<_>>();
        let rows = self.rows.iter().map(Row::rust).collect::<Vec<_>>();
        syn::parse_quote!({ #(#views)* ::feotest::criteria::Criteria::of([#(#rows),*]) })
    }
}
impl Row {
    fn rust(&self) -> syn::Expr {
        let name = &self.name;
        let mut chain: syn::Expr = match self.target {
            Target::Rate(rate) => {
                syn::parse_quote!(::feotest::criteria::Criterion::meeting().pass_rate(#rate).name(#name))
            }
            Target::Empirical => {
                syn::parse_quote!(::feotest::criteria::Criterion::empirical().pass_rate().name(#name))
            }
            Target::Zero => {
                syn::parse_quote!(::feotest::criteria::Criterion::meeting().zero_failures().name(#name))
            }
        };
        if let Some(slack) = &self.slack {
            let value: syn::Expr = match slack {
                Slack::Count(n) => {
                    let literal = syn::LitInt::new(
                        &n.to_string(),
                        syn::parse_str::<syn::Ident>("count").unwrap().span(),
                    );
                    syn::parse_quote!(::feotest::criteria::OptionalSlack::Count(#literal))
                }
                Slack::Percent(p) => {
                    syn::parse_quote!(::feotest::criteria::OptionalSlack::AuthoredPercentage(#p.parse().expect("schema-validated percentage")))
                }
            };
            chain = syn::parse_quote!(#chain.optional_slack(#value));
        }
        for check in &self.checks {
            chain = check.rust(&chain, self.checks.len() > 1 || self.slack.is_some());
        }
        syn::parse_quote!(#chain.build())
    }
}
impl Check {
    fn rust(&self, chain: &syn::Expr, scoped: bool) -> syn::Expr {
        let label = self.op.label();
        let origin = &self.origin;
        let mut policy: syn::Expr = if self.input.is_some() {
            syn::parse_quote!(::feotest::criteria::CheckPolicy::from_input_origin(#origin))
        } else {
            syn::parse_quote!(::feotest::criteria::CheckPolicy::from_origin(#origin))
        };
        if self.optional {
            policy = syn::parse_quote!(#policy.optional());
        }
        if let Some(i) = self.input {
            policy = syn::parse_quote!(#policy.when(|input:&Input|input.ordinal==#i));
        }
        let predicate: syn::Expr = match &self.op {
            Op::Custom(path) => syn::parse_quote!(#path),
            Op::Parses => syn::parse_quote!(|_| Ok(())),
            op if self.selected_view
                || matches!(op, Op::Comparison(_, _) | Op::Boolean(_) | Op::Null) =>
            {
                let comparison: syn::Expr = match op {
                    Op::Comparison(_, expr) => expr.clone(),
                    Op::Boolean(value) => {
                        syn::parse_quote!(::feotest::criteria::json::Comparison::Boolean(#value))
                    }
                    Op::Null => syn::parse_quote!(::feotest::criteria::json::Comparison::Null),
                    Op::Equals(text) => {
                        syn::parse_quote!(::feotest::criteria::json::Comparison::Equals(#text))
                    }
                    Op::NotEquals(text) => {
                        syn::parse_quote!(::feotest::criteria::json::Comparison::NotEquals(#text))
                    }
                    Op::Contains(text) => {
                        syn::parse_quote!(::feotest::criteria::json::Comparison::Contains(#text))
                    }
                    Op::OneOf(items) => {
                        syn::parse_quote!(::feotest::criteria::json::Comparison::OneOf(&[#(#items),*]))
                    }
                    Op::Custom(_) | Op::Parses => unreachable!(),
                };
                let selector: syn::Expr = self.selector.as_ref().map_or_else(
                    || syn::parse_quote!(None),
                    |path| syn::parse_quote!(Some(#path)),
                );
                let registered = self.registered;
                syn::parse_quote!({#comparison.on(#selector,#label,#registered)})
            }
            op => {
                let (test, reason): (syn::Expr, String) = match op {
                    Op::Contains(text) => (
                        syn::parse_quote!(value.contains(#text)),
                        format!("expected substring {text:?}"),
                    ),
                    Op::Equals(text) => (
                        syn::parse_quote!(value==#text),
                        format!("expected {text:?}"),
                    ),
                    Op::NotEquals(text) => (
                        syn::parse_quote!(value!=#text),
                        format!("unexpected value {text:?}"),
                    ),
                    Op::OneOf(items) => (
                        syn::parse_quote!([#(#items),*].contains(&value.as_str())),
                        format!("expected one of {items:?}"),
                    ),
                    _ => unreachable!(),
                };
                syn::parse_quote!(|value:&::std::string::String| if #test { Ok(()) } else {Err(::feotest::model::ContractViolation::new(#label,#reason))})
            }
        };
        match (&self.view, scoped || self.optional || self.input.is_some()) {
            (Some(view), _) => {
                syn::parse_quote!(#chain.satisfies_view(#label,#policy,#view.clone(),#predicate))
            }
            (None, true) => syn::parse_quote!(#chain.satisfies_scoped(#label,#policy,#predicate)),
            (None, false) => syn::parse_quote!(#chain.satisfies(#label,#predicate)),
        }
    }
}
