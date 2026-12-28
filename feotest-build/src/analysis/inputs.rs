//! Join each input with its host signature before emitting invocation syntax.
use crate::{
    bindings::{Inputs, Scalar},
    syntax::Input,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use syn::{Expr, Type, parse_quote};

pub enum Signature {
    Exchange,
    Text,
    Positional(Vec<Scalar>),
    Structured,
}
impl Signature {
    fn layout(&self) -> (Type, Vec<Type>, Vec<Expr>) {
        match self {
            Self::Text => unreachable!("text handled separately"),
            Self::Exchange => (
                parse_quote!(::feotest::judging::JudgeRequest),
                vec![parse_quote!(&::feotest::judging::JudgeRequest)],
                vec![parse_quote!(&input.value)],
            ),
            Self::Structured => (
                parse_quote!(::feotest::service_contract::declared_input::DeclaredInput),
                vec![parse_quote!(
                    &::feotest::service_contract::declared_input::DeclaredInput
                )],
                vec![parse_quote!(&input.value)],
            ),
            Self::Positional(params) => {
                let types: Vec<Type> = params
                    .iter()
                    .map(|k| match k {
                        Scalar::Text => parse_quote!(&'static str),
                        Scalar::Number => parse_quote!(f64),
                        Scalar::Integer => parse_quote!(i64),
                        Scalar::Unsigned => parse_quote!(u64),
                        Scalar::Boolean => parse_quote!(bool),
                    })
                    .collect();
                let args = (0..params.len())
                    .map(|i| {
                        let index = syn::Index::from(i);
                        parse_quote!(input.value.#index)
                    })
                    .collect();
                (parse_quote!((#(#types,)*)), types, args)
            }
        }
    }
}
impl From<Inputs<'_>> for Signature {
    fn from(value: Inputs<'_>) -> Self {
        match value {
            Inputs::Text => Self::Text,
            Inputs::Positional(k) => Self::Positional(k.to_vec()),
            Inputs::Structured => Self::Structured,
        }
    }
}
pub struct Corpus {
    pub input_type: Type,
    pub wrapper: Option<syn::ItemStruct>,
    pub entries: Vec<Expr>,
    pub identities: Vec<Value>,
    pub arguments: Vec<Expr>,
    pub parameters: Vec<Type>,
    pub key: Option<syn::ImplItemFn>,
}
fn text_lit(s: &str) -> Expr {
    parse_quote!(#s)
}
fn scalar(v: &Value) -> Result<Expr, String> {
    Ok(match v {
        Value::String(s) => parse_quote!(Argument::Text(#s)),
        Value::Bool(b) => parse_quote!(Argument::Boolean(#b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                parse_quote!(Argument::Integer(#i))
            } else if let Some(u) = n.as_u64() {
                parse_quote!(Argument::Unsigned(#u))
            } else {
                let f = n.as_f64().ok_or("unsupported numeric range")?;
                parse_quote!(Argument::Number(#f))
            }
        }
        _ => return Err("expected a scalar argument".into()),
    })
}
fn part(v: &Value) -> Result<(Expr, Value), String> {
    if let Some(s) = v["text"].as_str() {
        return Ok((parse_quote!(Part::Text(#s)), json!(s)));
    }
    let (kind, data) = v
        .as_object()
        .and_then(|m| m.iter().next())
        .ok_or("expected a message part")?;
    let media: syn::Ident = syn::parse_str(match kind.as_str() {
        "image" => "Image",
        "audio" => "Audio",
        "document" => "Document",
        "file" => "File",
        _ => return Err(format!("unknown file kind {kind}")),
    })
    .expect("static identifier");
    let bytes: Vec<u8> =
        serde_json::from_value(data["bytes"].clone()).map_err(|e| e.to_string())?;
    let filename = data["filename"].as_str().ok_or("missing media filename")?;
    let sha = format!("{:x}", Sha256::digest(&bytes));
    let literal = syn::LitByteStr::new(&bytes, proc_macro2::Span::call_site());
    Ok((
        parse_quote!(Part::File{kind:MediaKind::#media,filename:#filename,bytes:#literal}),
        json!({"file":{"kind":kind,"sha256":sha}}),
    ))
}
fn structured(v: &Value) -> Result<(Expr, Value), String> {
    let (expr, key): (Expr, Value) = if v.is_object()
        || v.as_array()
            .is_some_and(|xs| xs.iter().any(Value::is_object))
    {
        let parts = v
            .as_array()
            .map_or_else(|| std::slice::from_ref(v), Vec::as_slice);
        let (parts, mut keys): (Vec<_>, Vec<_>) = parts
            .iter()
            .map(part)
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .unzip();
        let key = if keys.len() == 1 {
            keys.remove(0)
        } else {
            json!({"parts":keys})
        };
        (parse_quote!(DeclaredInput::Message(&[#(#parts),*])), key)
    } else if let Some(xs) = v.as_array() {
        let args = xs.iter().map(scalar).collect::<Result<Vec<_>, _>>()?;
        (
            parse_quote!(DeclaredInput::Arguments(&[#(#args),*])),
            v.clone(),
        )
    } else {
        let arg = scalar(v)?;
        (parse_quote!(DeclaredInput::Scalar(#arg)), v.clone())
    };
    Ok((
        parse_quote!({use ::feotest::service_contract::declared_input::*; #expr}),
        key,
    ))
}
fn exchange(v: &Value) -> Result<Expr, String> {
    let input = v["input"]
        .as_str()
        .ok_or("judged exchange needs a text input")?;
    let response = v["response"]
        .as_str()
        .ok_or("judged exchange needs a text response")?;
    let mut request: Expr = parse_quote!(::feotest::judging::JudgeRequest::new(#input,#response));
    if let Some(rubric) = v["rubric"].as_str() {
        request = parse_quote!(#request.with_rubric(#rubric));
    }
    Ok(request)
}
impl Corpus {
    pub fn bind(
        inputs: Vec<Input>,
        signature: &Signature,
        indexed: bool,
        judged: bool,
    ) -> Result<Self, String> {
        let values: Vec<_> = inputs.into_iter().map(|i| i.value).collect();
        if matches!(signature, Signature::Text) {
            return Self::text(&values, indexed);
        }
        Self::structured(&values, signature, indexed, judged)
    }
    fn text(values: &[Value], indexed: bool) -> Result<Self, String> {
        if !indexed {
            let entries = values
                .iter()
                .map(|v| {
                    let s = v.as_str().ok_or("expected one text argument")?;
                    Ok(parse_quote!(::std::string::String::from(#s)))
                })
                .collect::<Result<_, String>>()?;
            return Ok(Self {
                identities: values.to_vec(),
                input_type: parse_quote!(::std::string::String),
                wrapper: None,
                entries,
                arguments: vec![parse_quote!(input)],
                parameters: vec![parse_quote!(&str)],
                key: None,
            });
        }
        {
            let entries = values
                .iter()
                .enumerate()
                .map(|(ordinal, v)| {
                    let s = v.as_str().ok_or("expected one text argument")?;
                    Ok(parse_quote!(Input{ordinal:#ordinal,text: ::std::string::String::from(#s)}))
                })
                .collect::<Result<_, String>>()?;
            Ok(Self {
                identities: values.to_vec(),
                input_type: parse_quote!(Input),
                wrapper: Some(parse_quote!(
                    #[derive(Clone, Debug)]
                    pub struct Input {
                        ordinal: usize,
                        pub text: ::std::string::String,
                    }
                )),
                entries,
                arguments: vec![parse_quote!(&input.text)],
                parameters: vec![parse_quote!(&str)],
                key: Some(parse_quote!(
                    fn baseline_input_key(&self, input: &Input) -> Option<String> {
                        Some(input.text.clone())
                    }
                )),
            })
        }
    }
    fn structured(
        values: &[Value],
        signature: &Signature,
        indexed: bool,
        judged: bool,
    ) -> Result<Self, String> {
        let mut entries = Vec::new();
        let mut identities = Vec::new();

        let (ty, parameters, arguments) = signature.layout();
        for (ordinal, v) in values.iter().enumerate() {
            let (expr, key) = match signature {
                Signature::Text => unreachable!("text handled separately"),
                Signature::Exchange => {
                    let request = exchange(v)?;
                    let parts = ["input", "response", "rubric"]
                        .iter()
                        .filter_map(|key| v.get(*key).cloned())
                        .collect();
                    (request, Value::Array(parts))
                }
                Signature::Structured => structured(v)?,
                Signature::Positional(params) => {
                    let args = v
                        .as_array()
                        .map_or_else(|| std::slice::from_ref(v), Vec::as_slice);
                    if args.len() != params.len() {
                        return Err(format!(
                            "inputs[{ordinal}]: expected {} arguments",
                            params.len()
                        ));
                    }
                    let terms = args
                        .iter()
                        .zip(params)
                        .map(|(v, k)| {
                            match k {
                                Scalar::Text => v.as_str().map(text_lit),
                                Scalar::Number => v.as_f64().map(|n| parse_quote!(#n)),
                                Scalar::Integer => v.as_i64().map(|i| parse_quote!(#i)),
                                Scalar::Unsigned => v.as_u64().map(|u| parse_quote!(#u)),
                                Scalar::Boolean => v.as_bool().map(|b| parse_quote!(#b)),
                            }
                            .ok_or_else(|| format!("inputs[{ordinal}]: expected {k:?}"))
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    (parse_quote!((#(#terms,)*)), v.clone())
                }
            };
            identities.push(key.clone());
            let identity = key.to_string();
            let judge_text = key.as_str().unwrap_or(&identity);
            let judge_value: Option<syn::FieldValue> =
                judged.then(|| parse_quote!(judge_text:#judge_text));
            let ordinal_value: Option<syn::FieldValue> =
                indexed.then(|| parse_quote!(ordinal:#ordinal));
            let extra_fields = ordinal_value.into_iter().chain(judge_value);
            entries.push(parse_quote!(Input{value:#expr,identity:#identity,#(#extra_fields),*}));
        }
        let key = {
            parse_quote!(
                fn typed_input_identity(
                    &self,
                    input: &Input,
                ) -> Option<::feotest::service_contract::InputIdentity> {
                    Some(
                        input
                            .identity
                            .parse()
                            .expect("compiler-encoded input identity"),
                    )
                }
            )
        };
        let ordinal_field: Option<syn::Field> = indexed.then(|| parse_quote!(ordinal:usize));
        let judge_field: Option<syn::Field> = judged.then(|| parse_quote!(judge_text:&'static str));
        let extra_fields = ordinal_field.into_iter().chain(judge_field);
        Ok(Self {
            identities,
            input_type: parse_quote!(Input),
            wrapper: Some(
                parse_quote!(#[derive(Clone,Debug)] pub struct Input{value:#ty,identity:&'static str,#(#extra_fields),*}),
            ),
            entries,
            parameters,
            arguments,
            key: Some(key),
        })
    }
}
