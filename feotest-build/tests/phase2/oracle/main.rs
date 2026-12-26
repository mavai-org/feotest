//! Execute the compiled contracts against local values with independently specified verdicts.
use feotest::{
    controls::{Cost, ExecutionConfig, TokenLedger},
    criteria::Sample,
    model::{ContractViolation, InvokeError, Outcome},
    service_contract::{
        InputIdentity, ServiceContract,
        declared_input::{Argument, DeclaredInput, MediaKind, Part},
    },
};
macro_rules! module {
    ($id:ident,$file:literal) => {
        mod $id {
            include!(concat!(env!("OUT_DIR"), "/", $file, ".rs"));
        }
    };
}
module!(views, "views");
module!(scalar, "scalar");
module!(sets, "sets");
module!(claim, "claim");
module!(duplicates, "duplicates");
module!(files, "files");
module!(roots, "roots");
module!(partial, "partial");
module!(default_view, "default_view");
module!(paced, "feotest_contract");
module!(projections, "projections");
module!(model, "model");
fn local_model(
    cfg: feotest::service_contract::model_configuration::ModelConfiguration,
) -> impl Fn(&DeclaredInput, &mut Cost) -> Result<String, InvokeError> {
    use feotest::service_contract::model_configuration::{Capability, ModelProvider};
    assert_eq!(cfg.provider, ModelProvider::OpenAi);
    assert_eq!(cfg.model, Some("gpt-4o-mini"));
    assert_eq!((cfg.temperature, cfg.top_p), (Some(0.2), Some(0.9)));
    assert_eq!(cfg.max_tokens, 8000);
    assert_eq!(cfg.deadline.as_millis(), 120000);
    assert_eq!(
        cfg.capabilities,
        &[Capability::ImageInput, Capability::ResponseSchema]
    );
    assert_eq!(cfg.response_schema.unwrap()["required"][0], "items");
    message
}
fn echo(s: &str, _: &mut Cost) -> Result<String, InvokeError> {
    Ok(s.into())
}
fn project(s: &String) -> Result<InputIdentity, ContractViolation> {
    feotest::criteria::json::parse(s)
}
fn xml_reader(s: &String) -> Result<feotest::criteria::json::XmlDocument, ContractViolation> {
    feotest::criteria::json::xml(s)
}
fn looks_right(_: &String) -> Outcome {
    Ok(())
}
fn revision() -> String {
    "offline-v1".into()
}
fn positional(s: &str, n: i64, b: bool, _: &mut Cost) -> Result<String, InvokeError> {
    assert_eq!((n, b), (2, true));
    Ok(s.into())
}
fn message(input: &DeclaredInput, _: &mut Cost) -> Result<String, InvokeError> {
    let s = match input {
        DeclaredInput::Scalar(Argument::Text(s)) => s,
        DeclaredInput::Arguments(
            [
                Argument::Text("milk"),
                Argument::Integer(2),
                Argument::Boolean(true),
            ],
        ) => "arguments",
        DeclaredInput::Message(
            [
                Part::Text(_),
                Part::File {
                    kind: MediaKind::Image,
                    filename: "swatch.png",
                    bytes,
                },
            ],
        ) => {
            assert!(bytes.starts_with(b"\x89PNG"));
            "image"
        }
        DeclaredInput::Message(
            [
                Part::File {
                    kind: MediaKind::Audio,
                    filename: "clip.m4a",
                    bytes,
                },
            ],
        ) => {
            assert!(!bytes.is_empty());
            "fox"
        }
        other => panic!("unexpected input {other:?}"),
    };
    Ok(s.to_string())
}
fn check<C: ServiceContract<Output = String>>(
    contract: &C,
    input: &C::Input,
    text: &str,
    want: &[bool],
) {
    let results = contract
        .criteria()
        .evaluate_sample(
            &Sample::new(input, &text.to_owned()),
            &mut TokenLedger::new(),
        )
        .unwrap();
    assert_eq!(
        results.iter().map(|row| row.passed()).collect::<Vec<_>>(),
        want,
        "{} {text}",
        contract.id()
    );
}
fn main() {
    let model = model::Contract::new();
    let i = model::inputs();
    let output = model.invoke(&i[0], &mut Cost::new("offline")).unwrap();
    check(&model, &i[0], &output, &[true]);
    let p = projections::Contract;
    let i = projections::inputs();
    check(&p, &i[0], "<r><n>4.25</n></r>", &[true, false, false]);
    check(&p, &i[0], "value: no", &[false, true, false]);
    check(&p, &i[0], "true", &[false, false, false]);
    check(&p, &i[0], r#"{"value":"no"}"#, &[false, true, true]);
    let c = views::Contract;
    let i = views::inputs();
    check(
        &c,
        &i[0],
        r#"{"items":[{"name":"milk"}],"namesUnique":true}"#,
        &[true, false, true],
    );
    check(
        &c,
        &i[0],
        "<receipt><total>12.00</total></receipt>",
        &[false, false, false],
    );
    let c = scalar::Contract;
    let i = scalar::inputs();
    let quote = r#"{"premium":2637.8,"excess":"5e2","instalment-fee":1,"items":[{"price":0}],"tax-rate":0.1,"term-months":12,"instalments":12,"holder":"  FRAU  beispiel","status":"open"}"#;
    check(&c, &i[0], quote, &[true]);
    check(&c, &i[1], quote, &[false]);
    check(&c, &i[0], &quote.replace("5e2", "500.01"), &[false]);
    let c = sets::Contract;
    let i = sets::inputs();
    let doc = r#"{"buildings":[{"name":"Nebengebäude"},{"name":"Hauptgebäude"},{"name":"Nebengebäude"}],"rents":[{"amount":950.5},{"amount":1200}]}"#;
    check(&c, &i[0], doc, &[true]);
    check(&c, &i[1], doc, &[false]);
    check(
        &c,
        &i[0],
        &doc.replacen("Nebengebäude", "Hauptgebäude", 1),
        &[false],
    );
    let c = claim::Contract;
    let i = claim::inputs();
    let doc = r#"{"applicableTerms":["Allgemeine Bedingungen (AB) - Gemeinsame Bestimmungen; 12.2022","Kundeninformation nach VVG; 09.2021","Zusatzbedingungen (ZB) - Terrorismusversicherung","Zusatzbedingungen (ZB) - Elementarschadenversicherung"],"recommendedClauses":["Grunddeckung","Diebstahl","Erdbeben","extra"],"notedExclusions":[]}"#;
    check(&c, &i[0], doc, &[true]);
    check(&c, &i[0], &doc.replace("Diebstahl", "Erdbeben"), &[false]);
    let c = duplicates::Contract;
    let i = duplicates::inputs();
    check(
        &c,
        &i[0],
        r#"{"terms":["Grunddeckung","Glasbruch"]}"#,
        &[true],
    );
    check(
        &c,
        &i[0],
        r#"{"terms":["Grunddeckung","unexpected"]}"#,
        &[false],
    );
    let c = partial::Contract;
    let i = partial::inputs();
    check(&c, &i[0], r#"{"offerId":"T802739355"}"#, &[true, false]);
    let c = default_view::Contract;
    let i = default_view::inputs();
    check(
        &c,
        &i[0],
        r#"{"offerId":"t802739355","items":[{"name":"tea"}]}"#,
        &[true],
    );
    let mut cost = Cost::new("offline");
    let c = files::Contract;
    assert_eq!(
        c.test_intent(),
        feotest::statistics::rules::TestIntent::Smoke
    );
    let results: Vec<_> = files::inputs()
        .iter()
        .map(|i| c.invoke(i, &mut cost).unwrap())
        .collect();
    assert_eq!(
        results,
        [
            "a plain scalar instruction",
            "arguments",
            "image",
            "The quick brown fox jumps over the lazy dog.\n",
            "fox"
        ]
    );
    let i = files::inputs();
    check(&c, &i[4], "wolf", &[false]);
    check(&c, &i[4], "fox", &[true]);
    let r = roots::inputs();
    assert_eq!(roots::Contract.invoke(&r[1], &mut cost).unwrap(), "image");
    let c = paced::Contract;
    assert_eq!(c.resolve_covariates().get("revision"), Some("offline-v1"));
    let i = paced::inputs();
    assert_eq!(c.invoke(&i[0], &mut cost).unwrap(), "milk");
    let config = c.configure_run(ExecutionConfig::new(1));
    assert_eq!(config.time_budget().unwrap().as_millis(), 60000);
    assert_eq!(config.pacing_config().unwrap().effective_delay_ms(), 250);
}
