//! Resolve deterministic postconditions into a typed program before Rust emission.
use super::Diagnostic;
use crate::{bindings::Binding, syntax};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) struct Criteria {
    pub choice_judged: bool,
    judges: Vec<(syn::Ident, syn::Expr)>,
    pub views: Vec<(syn::Ident, syn::Expr)>,
    pub rows: Vec<Row>,
}
pub(super) struct Row {
    pub name: String,
    pub target: Target,
    confidence: Option<f64>,
    tolerate: Option<f64>,
    threshold_origin: Option<syn::Ident>,
    contract_ref: Option<String>,
    pub checks: Vec<Check>,
    described: bool,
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
    pub descriptor: super::assessment::Descriptor,
    judge_id: Option<syn::Ident>,
    pub origin: String,
    pub input: Option<usize>,
    pub optional: bool,
    pub view: Option<syn::Ident>,
    expected: Option<Vec<String>>,
    selected_view: bool,
    registered: bool,
    selector: Option<String>,
}
pub(super) enum Op {
    Judge {
        name: String,
        rubric: Option<Rubric>,
    },
    Bound(&'static str, Vec<syn::Expr>),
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

pub(super) enum Rubric {
    Literal(String),
    Bound(Vec<String>),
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
    fn comparison(&self) -> syn::Expr {
        match self {
            Self::Comparison(_, expr) => expr.clone(),
            Self::Boolean(value) => {
                syn::parse_quote!(::feotest::criteria::json::Comparison::Boolean(#value))
            }
            Self::Null => syn::parse_quote!(::feotest::criteria::json::Comparison::Null),
            Self::Equals(text) => {
                syn::parse_quote!(::feotest::criteria::json::Comparison::Equals(#text))
            }
            Self::NotEquals(text) => {
                syn::parse_quote!(::feotest::criteria::json::Comparison::NotEquals(#text))
            }
            Self::Contains(text) => {
                syn::parse_quote!(::feotest::criteria::json::Comparison::Contains(#text))
            }
            Self::OneOf(items) => {
                syn::parse_quote!(::feotest::criteria::json::Comparison::OneOf(&[#(#items),*]))
            }
            Self::Bound(_, _) | Self::Custom(_) | Self::Parses | Self::Judge { .. } => {
                unreachable!()
            }
        }
    }
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Judge { .. } => "judge",
            Self::Contains(_) => "contains",
            Self::Equals(_) => "equals",
            Self::NotEquals(_) => "not-equals",
            Self::OneOf(_) => "one-of",
            Self::Custom(_) => "satisfies",
            Self::Parses => "parses",
            Self::Boolean(_) => "is",
            Self::Null => "is-null",
            Self::Comparison(label, _) | Self::Bound(label, _) => label,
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

fn resolved_op(
    form: &Value,
    origin: &str,
    bindings: &[Binding<'_>],
    bound: bool,
) -> Result<Op, Diagnostic> {
    let required_text = |k: &str| {
        form[k]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| diagnostic(format!("{origin}.{k}: expected text")))
    };
    let op = if let Some(name) = form["judge"].as_str() {
        Op::Judge {
            name: name.to_owned(),
            rubric: form["rubric"]
                .as_str()
                .map(|s| Rubric::Literal(s.to_owned())),
        }
    } else if form.get("contains").is_some() {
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
    } else if let Some((label, expr)) = super::comparison::bind(form, bound).map_err(diagnostic)? {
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
    Ok(op)
}

fn bound_op(
    form: &Value,
    origin: &str,
    bindings: &[Binding<'_>],
    tables: &crate::operands::Tables,
) -> Result<Op, Diagnostic> {
    let Some(table) = tables.get(origin) else {
        return resolved_op(form, origin, bindings, false);
    };
    let key = &table.operator;
    let values = &table.values;
    if key == "rubric" {
        return Ok(Op::Judge {
            name: form["judge"].as_str().expect("validated judge").to_owned(),
            rubric: Some(Rubric::Bound(
                values
                    .iter()
                    .map(|v| v.as_str().expect("resolved rubric text").to_owned())
                    .collect(),
            )),
        });
    }
    let mut concrete = form.clone();
    let mut ops = Vec::with_capacity(values.len());
    for value in values {
        concrete[key] = value.clone();
        ops.push(resolved_op(&concrete, origin, bindings, true)?);
    }
    Ok(Op::Bound(
        ops[0].label(),
        ops.iter().map(Op::comparison).collect(),
    ))
}

fn check(
    form: &Value,
    origin: String,
    input: Option<usize>,
    views: &Views,
    default: Option<&str>,
    bindings: &[Binding<'_>],
    tables: &crate::operands::Tables,
) -> Result<Check, Diagnostic> {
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
                    | "judge"
                    | "rubric"
                    | "optional"
            )
        {
            return Err(diagnostic(format!("{origin}.{key}: lowering unavailable")));
        }
    }
    let op = bound_op(form, &origin, bindings, tables)?;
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
        descriptor: super::assessment::Descriptor::new(form, op.label(), default),
        op,
        expected: tables
            .get(&origin)
            .filter(|table| table.operator != "rubric")
            .map(|table| {
                table
                    .values
                    .iter()
                    .map(|v| super::assessment::bounded(&super::assessment::encode(v)))
                    .collect()
            }),
        judge_id: None,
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
            let mut row = Row::bind(i, source, &names, bindings, &contract.operands)?;
            for (ordinal, input) in contract.inputs.iter().enumerate() {
                if let Some(expected) = &input.expected {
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
                            &contract.operands,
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
        Ok(Self {
            views,
            rows,
            choice_judged: false,
            judges: Vec::new(),
        })
    }
}
fn threshold_origin(source: &Value) -> Result<Option<syn::Ident>, Diagnostic> {
    source["threshold-origin"]
        .as_str()
        .map(|o| match o {
            "policy" => Ok(quote::format_ident!("Policy")),
            "slo" => Ok(quote::format_ident!("Slo")),
            "sla" => Ok(quote::format_ident!("Sla")),
            _ => Err(diagnostic("invalid threshold-origin")),
        })
        .transpose()
}
impl Row {
    fn bind(
        index: usize,
        source: &Value,
        views: &Views,
        bindings: &[Binding<'_>],
        tables: &crate::operands::Tables,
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
            "threshold-origin",
            "contract-ref",
            "zero-failures",
            "optional-slack",
            "confidence",
            "tolerate",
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
                tables,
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
                tables,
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
            confidence: source["confidence"].as_f64(),
            tolerate: source["tolerate"].as_f64(),
            threshold_origin: threshold_origin(source)?,
            contract_ref: source["contract-ref"].as_str().map(str::to_owned),
            checks,
            described: !tables.is_empty(),
            slack,
        })
    }
}

impl Criteria {
    pub fn resolve_judges(&mut self, services: &syntax::Services) -> Result<(), Diagnostic> {
        let mut resolved = BTreeMap::new();
        for check in self.rows.iter_mut().flat_map(|r| &mut r.checks) {
            if let Op::Judge { name, .. } = &check.op {
                let id = if let Some(id) = resolved.get(name) {
                    id
                } else {
                    let definition = services
                        .services
                        .get(name)
                        .ok_or_else(|| Diagnostic::MissingService(name.clone()))?;
                    self.choice_judged |= definition.kind == "decision-model";
                    let builder = super::judge::builder(name, definition)?;
                    let id = quote::format_ident!("judge_{}", self.judges.len());
                    self.judges.push((id.clone(), builder));
                    resolved.entry(name.clone()).or_insert(id)
                };
                check.judge_id = Some(id.clone());
            }
        }
        Ok(())
    }
    pub fn bound(&self) -> bool {
        self.rows.iter().flat_map(|r| &r.checks).any(|c| {
            matches!(
                c.op,
                Op::Bound(_, _)
                    | Op::Judge {
                        rubric: Some(Rubric::Bound(_)),
                        ..
                    }
            )
        })
    }

    pub fn judged(&self) -> bool {
        !self.judges.is_empty()
    }
    pub fn rust(&self) -> syn::Expr {
        let views = self
            .views
            .iter()
            .map(|(id, transform)| -> syn::Stmt {
                syn::parse_quote!(let #id = ::feotest::criteria::SharedView::new(#transform);)
            })
            .collect::<Vec<_>>();
        let judges = self.judges.iter().map(|(id, builder)| -> syn::Stmt {
            syn::parse_quote!(let #id: ::std::sync::Arc<dyn ::feotest::judging::Judge> = #builder;)
        });
        let rows = self.rows.iter().map(Row::rust).collect::<Vec<_>>();
        let admission = self
            .rows
            .iter()
            .any(|r| matches!(r.target, Target::Empirical))
            .then(|| quote::quote!(.with_opportunistic_empirical()));
        syn::parse_quote!({ #(#judges)* #(#views)* ::feotest::criteria::Criteria::of([#(#rows),*]) #admission })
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
        if let Some(confidence) = self.confidence {
            chain = syn::parse_quote!(#chain.confidence(#confidence));
        }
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
        for (ordinal, check) in self.checks.iter().enumerate() {
            chain = check.rust(
                &chain,
                self.checks.len() > 1 || self.slack.is_some() || self.described,
                self.described.then_some(ordinal),
            );
        }
        let origin = self
            .threshold_origin
            .as_ref()
            .map(|o| quote::quote!(.with_threshold_origin(::feotest::model::ThresholdOrigin::#o)));
        let reference = self
            .contract_ref
            .as_ref()
            .map(|r| quote::quote!(.with_contract_ref(#r)));
        let claim = self
            .tolerate
            .map(|rate| quote::quote!(.with_design_alternative_rate(#rate)));
        syn::parse_quote!(#chain.build() #origin #reference #claim)
    }
}
impl Check {
    fn policy(&self, ordinal: Option<usize>) -> syn::Expr {
        let label = self.op.label();
        let origin = &self.origin;
        let mut policy: syn::Expr = if self.input.is_some() {
            syn::parse_quote!(::feotest::criteria::CheckPolicy::from_input_origin(#origin))
        } else {
            syn::parse_quote!(::feotest::criteria::CheckPolicy::from_origin(#origin))
        };
        if let Some(ordinal) = ordinal {
            let id = if self.input.is_some() {
                format!(
                    "expected[{}].{label}",
                    self.origin.rsplit('/').next().expect("legacy index")
                )
            } else {
                format!("postconditions[{ordinal}].{label}")
            };
            let path = self
                .selector
                .as_ref()
                .map_or_else(|| quote::quote!(None), |p| quote::quote!(Some(#p)));
            policy = syn::parse_quote!(#policy.described(#id,#label,#path));
            if let Some(expected) = &self.expected {
                policy = syn::parse_quote!(#policy.with_expected(|input:&Input| [#(#expected),*][input.ordinal]));
            }
        }
        if self.optional {
            policy = syn::parse_quote!(#policy.optional());
        }
        if let Some(i) = self.input {
            policy = syn::parse_quote!(#policy.when(|input:&Input|input.ordinal==#i));
        }
        policy
    }
    fn rust(&self, chain: &syn::Expr, scoped: bool, ordinal: Option<usize>) -> syn::Expr {
        let policy = self.policy(ordinal);
        let label = self.op.label();
        if let Op::Judge { rubric, .. } = &self.op {
            let id = self.judge_id.as_ref().expect("resolved judge");
            let judge: syn::Expr = syn::parse_quote!(::feotest::criteria::Judging::by(#id.clone()));
            let registered = self.registered;
            let mut part: syn::Expr = self.view.as_ref().map_or_else(||syn::parse_quote!(#judge.whole_response()),|view| {
                let path: syn::Expr = self
                    .selector
                    .as_ref()
                    .map_or_else(|| syn::parse_quote!(None), |s| syn::parse_quote!(Some(#s)));
                syn::parse_quote!(#judge.view(#view.clone(),::feotest::criteria::json::judge_subject(#path,#registered)))
            });
            match rubric {
                Some(Rubric::Literal(text)) => {
                    part = syn::parse_quote!(#part.rubric(self.rubric(|_|Some(#text.to_owned()))));
                }
                Some(Rubric::Bound(texts)) => {
                    part = syn::parse_quote!(#part.rubric(self.rubric(|input|Some([#(#texts),*][input.ordinal].to_owned()))));
                }
                None => (),
            }
            return syn::parse_quote!(#chain.judged(#part.scoped(#policy)));
        }
        if let Op::Bound(_, operands) = &self.op {
            let selector: syn::Expr = self
                .selector
                .as_ref()
                .map_or_else(|| syn::parse_quote!(None), |p| syn::parse_quote!(Some(#p)));
            let registered = self.registered;
            let check: syn::Expr = syn::parse_quote!({
                let predicates = [#(#operands),*].map(|operand| operand.observing(#selector, #label, #registered));
                ::feotest::criteria::InputCheck::observing(move |input:&Input, value| predicates[input.ordinal](value))
            });
            return self.view.as_ref().map_or_else(
                || syn::parse_quote!(#chain.satisfies_bound(#label, #policy, #check)),
                |view| syn::parse_quote!(#chain.satisfies_bound_view(#label, #policy, #view.clone(), #check))
            );
        }
        let predicate: syn::Expr = match &self.op {
            Op::Custom(path) => syn::parse_quote!(#path),
            Op::Parses => syn::parse_quote!(|_| Ok(())),
            op if self.selected_view
                || matches!(op, Op::Comparison(_, _) | Op::Boolean(_) | Op::Null) =>
            {
                let comparison = op.comparison();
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
