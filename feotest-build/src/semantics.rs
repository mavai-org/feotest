//! Context-sensitive rules applied after schema validation and resource resolution.
use crate::symbols::Symbols;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

type Result<T = ()> = std::result::Result<T, String>;

fn entries(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn forms(value: &Value) -> Box<dyn Iterator<Item = &Value> + '_> {
    if value.is_array() {
        Box::new(entries(value))
    } else {
        Box::new(std::iter::once(value))
    }
}

fn placeholders(template: &str) -> Result<BTreeSet<&str>> {
    let mut names = BTreeSet::new();
    let mut rest = template;
    while let Some((prefix, suffix)) = rest.split_once("{{") {
        rest = suffix;
        if prefix.ends_with('\\') {
            continue;
        }
        let (name, tail) = rest
            .split_once("}}")
            .ok_or("judge-template-unknown-placeholder")?;
        rest = tail;
        if !matches!(name.trim(), "input" | "response" | "rubric") {
            return Err(format!("judge-template-unknown-placeholder: {name}"));
        }
        names.insert(name.trim());
    }
    if !names.contains("response") {
        return Err("judge-template-without-response".into());
    }
    Ok(names)
}

fn judge_configuration(config: &Value) -> Result {
    model_capabilities(config)?;
    if let Some(stock) = config["system-prompt"]["stock"].as_str() {
        if !matches!(
            stock,
            "judge/equivalent@1" | "judge/refused@1" | "judge/answers-the-question@1"
        ) {
            return Err(format!("judge-stock-unknown: {stock}"));
        }
    }
    if let Some(template) = config["request-template"].as_str() {
        placeholders(template)?;
    }
    Ok(())
}

fn overlay(base: &Value, delta: &Value) -> Value {
    let mut merged = base.clone();
    for (key, val) in delta.as_object().into_iter().flatten() {
        if key != "configurationName" {
            merged[key] = val.clone();
        }
    }
    if let Some(map) = merged.as_object_mut() {
        map.remove("configurationName");
    }
    merged
}

pub fn services(data: &Value, symbols: &Symbols<'_>) -> Result {
    for service in data["services"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
    {
        let kind = service["type"].as_str().expect("validated type");
        if !matches!(
            kind,
            "language-model" | "language-model-judge" | "decision-model"
        ) {
            symbols.resolve("type", kind)?;
        }
        let baseline = overlay(&service["configuration"], &Value::Null);
        if kind == "language-model" {
            model_capabilities(&baseline)?;
        }
        if kind == "language-model-judge" {
            judge_configuration(&baseline)?;
        }
        let mut points = vec![baseline.clone()];
        for delta in entries(&service["explorations"]) {
            let point = overlay(&baseline, delta);
            if kind == "language-model" {
                model_capabilities(&point)?;
            }
            if points.contains(&point) {
                return Err("exploration-duplicate-point".into());
            }
            if kind == "language-model-judge" {
                judge_configuration(&point)?;
            }
            points.push(point);
        }
        let opts = &service["optimizations"];
        let mut ids = BTreeSet::new();
        for opt in entries(opts) {
            if let Some(stepper) = opt["stepper"].as_str() {
                if !matches!(stepper, "linear-sweep" | "refining-grid") {
                    symbols.resolve("stepper", stepper)?;
                }
            }
            if let Some(scorer) = opt["scorer"].as_str() {
                symbols.resolve("scorer", scorer)?;
            }
            if let Some(id) = opt["id"].as_str() {
                if !ids.insert(id) {
                    return Err(format!("optimization-duplicate-id: {id}"));
                }
            } else if entries(opts).count() > 1 {
                return Err("optimization-id-required-when-multiple".into());
            }
            if opt.get("initial").is_some() {
                let point = overlay(&baseline, &opt["initial"]);
                if kind == "language-model" {
                    model_capabilities(&point)?;
                }
                if point == baseline {
                    return Err("optimization-initial-restates-baseline".into());
                }
                if kind == "language-model-judge" {
                    judge_configuration(&point)?;
                }
            }
            if opt["stepper"] == "refining-grid" {
                let config = &opt["stepper-config"];
                if let (Some(lo), Some(hi)) = (config["lo"].as_f64(), config["hi"].as_f64()) {
                    if lo >= hi {
                        return Err("stepper-refining-grid-bounds".into());
                    }
                }
                if let (Some(min), Some(step)) =
                    (config["min-step"].as_f64(), config["step"].as_f64())
                {
                    if min > step {
                        return Err("stepper-refining-grid-min-step".into());
                    }
                }
            }
        }
    }
    Ok(())
}

fn model_capabilities(config: &Value) -> Result {
    let provider = config["provider"].as_str().unwrap_or("generic");
    let permits = |cap: &str| match cap {
        "response-schema" | "image-input" => provider != "apertus",
        "document-input" => !matches!(provider, "apertus" | "ollama"),
        "audio-input" => matches!(provider, "openai" | "generic"),
        "thinking" | "prompt-caching" => provider == "anthropic",
        _ => false,
    };
    for capability in entries(&config["capabilities"]).filter_map(Value::as_str) {
        if !permits(capability) {
            return Err(format!(
                "provider {provider} cannot encode capability {capability}"
            ));
        }
    }
    Ok(())
}

fn judge(form: &Value, services: &Value, media: bool) -> Result {
    let Some(name) = form["judge"].as_str() else {
        return Ok(());
    };
    let definition = services["services"]
        .get(name)
        .ok_or_else(|| format!("judge-undeclared: {name}"))?;
    if definition["type"] == "decision-model" {
        crate::grammar::decision_judge(definition)?;
    } else if definition["type"] != "language-model-judge" {
        return Err(format!("judge-wrong-type: {name}"));
    }
    if media {
        return Err("judge-media-input".into());
    }
    let config = &definition["configuration"];
    let rubric = form.get("rubric").is_some();
    match (config["system-prompt"]["stock"].as_str(), rubric) {
        (Some("judge/equivalent@1"), false) => return Err("judge-stock-requires-rubric".into()),
        (Some("judge/refused@1" | "judge/answers-the-question@1"), true) => {
            return Err("judge-stock-takes-no-rubric".into());
        }
        _ => {}
    }
    if let Some(template) = config["request-template"].as_str() {
        if rubric && !placeholders(template)?.contains("rubric") {
            return Err("judge-template-takes-no-rubric".into());
        }
    }
    Ok(())
}

pub fn unique_members(set: &Value, key: &str) -> Vec<Value> {
    let mut values = Vec::new();
    for value in entries(&set[key]) {
        if values.iter().any(|prior| equivalent(prior, value)) {
            println!("cargo:warning=duplicate {key} set-of member");
        } else {
            values.push(value.clone());
        }
    }
    values
}
fn equivalent(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            x.to_string().parse::<bigdecimal::BigDecimal>().ok() == y.to_string().parse().ok()
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(v, w)| equivalent(v, w))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| equivalent(v, w)))
        }
        _ => a == b,
    }
}
pub fn minimum(set: &Value, n: usize) -> std::result::Result<usize, String> {
    use bigdecimal::{BigDecimal, ToPrimitive};
    let Some(floor) = set.get("min-present") else {
        return Ok(0);
    };
    let count = floor.as_u64().map_or_else(
        || {
            let p = floor
                .as_str()
                .and_then(|s| s.strip_suffix('%'))
                .and_then(|s| s.parse::<BigDecimal>().ok());
            p.and_then(|p| (p * BigDecimal::from(n as u64) / BigDecimal::from(100)).to_usize())
        },
        |u| usize::try_from(u).ok(),
    );
    count
        .filter(|c| *c < n)
        .ok_or_else(|| "set-of-min-present-bounds".into())
}
pub fn literal_operand(op: &str, value: &Value) -> Result {
    match op {
        "matches" => regex::Regex::new(value.as_str().expect("validated pattern"))
            .map(|_| ())
            .map_err(|e| e.to_string()),
        "set-of" => set_claim(value),
        _ => Ok(()),
    }
}

fn set_claim(set: &Value) -> Result {
    let required = unique_members(set, "required");
    let optional = unique_members(set, "optional");
    if let Some(shared) = optional
        .iter()
        .find(|v| required.iter().any(|w| equivalent(v, w)))
    {
        return Err(format!("set-of-lists-overlap: {shared}"));
    }
    minimum(set, optional.len()).map(|_| ())
}

/// A path with no explicit view uses a unique parses anchor, then the sole declared view.
pub fn default_view<'a>(criterion: &'a Value, sole_view: Option<&'a str>) -> Option<&'a str> {
    let mut anchors = std::iter::once(criterion)
        .chain(entries(&criterion["postconditions"]))
        .filter_map(|form| form["parses"].as_str());
    match (anchors.next(), anchors.next()) {
        (Some(view), None) => Some(view),
        _ => sole_view,
    }
}

fn subject(form: &Value, views: &BTreeMap<&str, &str>, default: Option<&str>) -> Result {
    if let Some(parse) = form["parses"].as_str() {
        if !views.contains_key(parse) {
            return Err(format!("parses-view-undeclared: {parse}"));
        }
    }
    let explicit = form["in"].as_str();
    if let Some(view) = explicit {
        if view != "raw" && !views.contains_key(view) {
            return Err(format!("view-undeclared: {view}"));
        }
    }
    if let Some(path) = form["path"].as_str() {
        let name = explicit.or(default).ok_or("default-view-unresolvable")?;
        let transform = views.get(name).ok_or("default-view-unresolvable")?;
        let xpath = match *transform {
            "xml" => true,
            "json" | "yaml" => false,
            _ => !path.starts_with('$'),
        };
        let valid = if xpath {
            sxd_xpath::Factory::new()
                .build(path)
                .is_ok_and(|p| p.is_some())
        } else {
            serde_json_path::JsonPath::parse(path).is_ok()
        };
        if !valid {
            return Err(format!("selection-expression-invalid: {path}"));
        }
    }
    if let Some(set) = form.get("set-of").filter(|v| v.get("from-input").is_none()) {
        set_claim(set)?;
    }
    Ok(())
}

fn media(input: &Value) -> bool {
    forms(input.get("input").unwrap_or(input)).any(|part| {
        ["image", "audio", "document", "file"]
            .iter()
            .any(|key| part.get(key).is_some())
    })
}

pub fn contract(data: &Value, paired: Option<&Value>, symbols: &Symbols<'_>) -> Result {
    let mut prior = None;
    for ceiling in ["p50", "p90", "p95", "p99"]
        .iter()
        .filter_map(|k| data["latency"][k].as_f64())
    {
        if prior.is_some_and(|p| p > ceiling) {
            return Err("latency-ceilings-decreasing".into());
        }
        prior = Some(ceiling);
    }
    let views: BTreeMap<_, _> = data["transforms"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.as_str(), v.as_str()?)))
        .collect();
    for transform in views.values() {
        if !matches!(*transform, "json" | "xml" | "yaml") {
            symbols.resolve("transform", transform)?;
        }
    }
    let only = (views.len() == 1).then(|| *views.first_key_value().unwrap().0);
    let inputs = &data["inputs"];
    let criteria = &data["criteria"];
    let mut expected_default = only;
    for criterion in entries(criteria) {
        let checks = || std::iter::once(criterion).chain(entries(&criterion["postconditions"]));
        let default = default_view(criterion, only);
        expected_default = default;
        for check in checks() {
            symbols.check(check)?;
            subject(check, &views, default)?;
            if let Some(s) = paired {
                judge(check, s, entries(inputs).any(media))?;
            }
        }
    }
    for input in entries(inputs) {
        if let Some(s) = paired {
            let under_test = &s["services"][data["service"].as_str().unwrap()]["type"];
            if under_test == "language-model" {
                let config = &s["services"][data["service"].as_str().unwrap()]["configuration"];
                for part in forms(input.get("input").unwrap_or(input)) {
                    for kind in ["audio", "document", "image", "file"] {
                        if part.get(kind).is_some()
                            && !entries(&config["capabilities"])
                                .any(|v| v == &format!("{kind}-input"))
                        {
                            return Err(format!("undeclared model input capability: {kind}"));
                        }
                    }
                }
            }
            let exchange = input.get("response").is_some();
            if under_test == "language-model-judge" && !exchange {
                return Err("judge-under-test-input-shape".into());
            }
            if under_test == "decision-model" && exchange {
                crate::grammar::decision_judge(&s["services"][data["service"].as_str().unwrap()])?;
            } else if under_test != "language-model-judge" && exchange {
                return Err("judged-exchange-without-judge".into());
            }
        }
        if let Some(expected) = input.get("expected") {
            if entries(criteria).count() != 1 {
                return Err("expected-requires-single-criterion".into());
            }
            for check in forms(expected) {
                symbols.check(check)?;
                subject(check, &views, expected_default)?;
                if let Some(s) = paired {
                    judge(check, s, media(input))?;
                }
            }
        }
    }
    Ok(())
}
