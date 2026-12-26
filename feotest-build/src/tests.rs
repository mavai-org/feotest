use super::*;
fn compile_text(contract: &str, services: &str, binding: &str) -> Result<String, String> {
    let program = analysis::check(
        syntax::parse(contract).map_err(|e| e.to_string())?,
        syntax::parse(services).map_err(|e| e.to_string())?,
        (binding, "crate::echo"),
    )
    .map_err(|e| e.render(Path::new("contract.yaml"), Path::new("services.yaml")))?;
    Ok(prettyplease::unparse(&program.rust()))
}
const CONTRACT: &str = r"format: mavai-contract/1
contract: polite-greeting
service: greeter
criteria:
  - name: polite
    threshold: 0.8
    contains: hello
inputs:
  - hello Alice
";
const SERVICES: &str = r"format: mavai-services/1
services:
  greeter:
    type: local-echo
    configuration: {}
";

#[test]
fn accepts_the_minimal_contract_and_derives_its_criterion_name() {
    let implicit = CONTRACT.replace("- name: polite\n    ", "- ");
    let explicit = CONTRACT.replace("name: polite", "name: criterion-1-contains");
    assert_eq!(
        compile_text(&implicit, SERVICES, "local-echo").unwrap(),
        compile_text(&explicit, SERVICES, "local-echo").unwrap()
    );
}

#[test]
fn refuses_invalid_contracts_and_unsupported_forms() {
    for (old, new) in [
        ("mavai-contract/1", "mavai-contract/2"),
        ("polite-greeting", "''"),
        ("service: greeter", "service: ''"),
        ("name: polite", "name: ''"),
        ("0.8", "0"),
        ("0.8", "1"),
        ("0.8", ".nan"),
        ("contains: hello", "contains: true"),
        ("  - hello Alice", "  - 17"),
        ("inputs:\n  - hello Alice", "inputs: []"),
        ("contains: hello", "judge: hello"),
        ("contains: hello", "contains: hello\n    optional: true"),
        ("name: polite", "name: polite\n    name: other"),
    ] {
        let source = CONTRACT.replace(old, new);
        let result = compile_text(&source, SERVICES, "local-echo");
        assert!(result.is_err(), "{source}");
    }
}

#[test]
fn accepts_only_one_registered_local_type_with_empty_configuration() {
    assert!(compile_text(CONTRACT, SERVICES, "local-echo").is_ok());
    assert!(compile_text(CONTRACT, SERVICES, "something-else").is_err());
    for (old, new) in [
        ("mavai-services/1", "mavai-services/2"),
        ("greeter:", "'':"),
        ("local-echo", "language-model"),
        ("local-echo", "language-model-judge"),
        ("type: local-echo", "type: ''"),
        ("{}", "{tone: quiet}"),
        ("{}", "null"),
        ("{}", "[]"),
        ("{}", "{}\n  another: {type: echo, configuration: {}}"),
    ] {
        let source = SERVICES.replace(old, new);
        let binding = if old == "local-echo" {
            new
        } else {
            "local-echo"
        };
        let accepted = compile_text(CONTRACT, &source, binding).is_ok();
        assert!(!accepted, "{source}");
    }
}

#[test]
fn resolution_errors_identify_the_failed_join() {
    let missing = CONTRACT.replace("service: greeter", "service: other");
    assert_eq!(
        compile_text(&missing, SERVICES, "local-echo").unwrap_err(),
        "contract.yaml: service \"other\" is absent from services.yaml"
    );
    let error = compile_text(CONTRACT, SERVICES, "different-type").unwrap_err();
    assert!(error.contains("services.yaml: services.greeter.type"));
    let error = analysis::check(
        syntax::parse(CONTRACT).unwrap(),
        syntax::parse(SERVICES).unwrap(),
        ("local-echo", "crate::echo();"),
    )
    .err()
    .expect("a statement is not a binding path");
    assert!(matches!(error, analysis::Diagnostic::Registration(_)));
}

#[test]
fn formatting_and_mapping_order_do_not_change_the_generated_module() {
    let reordered = r#"inputs: ["hello Alice"]
criteria: [{contains: hello, threshold: 0.8, name: polite}]
service: greeter
contract: polite-greeting
format: mavai-contract/1
"#;
    assert_eq!(
        compile_text(reordered, SERVICES, "local-echo").unwrap(),
        compile_text(CONTRACT, SERVICES, "local-echo").unwrap()
    );
}
