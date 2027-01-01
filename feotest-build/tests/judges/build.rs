use std::{env, fs, path::PathBuf};
fn main() -> Result<(), String> {
    let corpus = PathBuf::from("../../oracle/corpus/valid");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for (case, category) in [
        ("judge-undeclared", "judge-undeclared"),
        ("judge-wrong-type", "judge-wrong-type"),
        (
            "judge-stock-requires-rubric-criterion",
            "judge-stock-requires-rubric",
        ),
        ("judge-stock-takes-no-rubric", "judge-stock-takes-no-rubric"),
    ] {
        let invalid = corpus.join("../invalid").join(format!("{case}.yaml"));
        let refusal =
            feotest_build::compile_with_bindings(invalid, corpus.join("services-judges.yaml"), &[])
                .expect_err("invalid judge declaration");
        assert!(refusal.contains(category), "{case}: {refusal}");
    }
    for (module, contract, services) in [
        ("passages", "contract-bound-passages", "services-museum"),
        (
            "legacy_passages",
            "contract-legacy-passages",
            "services-museum",
        ),
        ("visitor", "contract-bound-visitor", "services-museum"),
        ("repeat", "contract-bound-repeat-file", "services-museum"),
        ("mixed", "contract-bound-mixed-sparse", "services-museum"),
        ("set_forms", "contract-bound-set-forms", "services-museum"),
        (
            "simple_forms",
            "contract-bound-simple-forms",
            "services-museum",
        ),
        ("criterion", "contract-judge-criterion", "services-judges"),
        ("post", "contract-judge-postconditions", "services-judges"),
        (
            "rubrics",
            "contract-judge-per-input-rubric",
            "services-judges",
        ),
        (
            "template",
            "contract-judge-request-template",
            "services-judge-request-template",
        ),
        (
            "calibration",
            "contract-judge-under-test",
            "services-judges",
        ),
        ("guard", "guard", "services-judges"),
        ("limited", "faults", "controlled"),
        ("faults", "faults", "retry"),
    ] {
        let contract = if matches!(contract, "guard" | "faults") {
            PathBuf::from(format!("{contract}.yaml"))
        } else {
            corpus.join(format!("{contract}.yaml"))
        };
        feotest_build::compile_with_bindings(
            contract,
            if matches!(module, "limited" | "faults") {
                PathBuf::from(format!("{services}.yaml"))
            } else {
                corpus.join(format!("{services}.yaml"))
            },
            &[],
        )?;
        fs::rename(
            out.join("feotest_contract.rs"),
            out.join(format!("{module}.rs")),
        )
        .map_err(|e| e.to_string())?;
    }
    choice_contracts(&out)
}

fn choice_contracts(out: &std::path::Path) -> Result<(), String> {
    use feotest_build::{Binding, Scalar};
    use serde_json::{Value, json};
    let corpus = PathBuf::from("../../oracle/corpus/decision-judge");
    println!("cargo:rerun-if-changed={}", corpus.display());
    let read = |name: &str| -> Value {
        serde_json::from_slice(&fs::read(corpus.join(format!("{name}.json"))).unwrap()).unwrap()
    };
    verify_admission(out, &read)?;
    let mut services = read("services");
    services["services"]["reference-checker"]["configuration"]["model"] = json!("mock/museum-v1");
    services["services"]["museum-desk"] = json!({"type":"fixture-desk","configuration":{"precision":0.0},"explorations":[{"precision":1.0}],"optimizations":[{
        "id":"sweep","stepper":"linear-sweep","stepper-config":{"key":"precision","step":1.0,"stop":1.0},"max-iterations":2
    }]});
    services["services"]["language-check"] = json!({"type":"language-model-judge","configuration":{"model":"mock/language","system-prompt":"Assess this reply."}});
    services["services"]["second-checker"] = services["services"]["reference-checker"].clone();
    let service_path = out.join("choice-services.yaml");
    fs::write(&service_path, services.to_string()).map_err(|e| e.to_string())?;
    let museum = read("contract");
    let mut population = museum.clone();
    population["criteria"][0]["threshold"] = json!(0.5);
    let mut mixed = museum.clone();
    mixed["criteria"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"language","threshold":0.5,"judge":"language-check"}));
    let mut documents = vec![
        ("museum".to_owned(), museum.clone()),
        ("qualify".into(), read("qualification")),
        ("population".into(), population),
        ("mixed".into(), mixed),
    ];
    for (i, case) in read("check-order").as_array().unwrap().iter().enumerate() {
        let mut contract = museum.clone();
        contract["inputs"].as_array_mut().unwrap().truncate(1);
        contract["criteria"] = json!([]);
        for (j, criterion) in case["criteria"].as_array().unwrap().iter().enumerate() {
            let mut forms = Vec::new();
            for check in criterion["checks"].as_array().unwrap() {
                let mut form = if check["judge"].is_null() {
                    json!({"contains":"never present"})
                } else {
                    json!({"judge":check["judge"],"rubric":format!("{}-{}",check["source"].as_str().unwrap(),check["outcome"].as_str().unwrap())})
                };
                if check["source"] == "criterion" && form.get("rubric").is_some() {
                    let key = format!("reference-{j}-{}", forms.len());
                    contract["inputs"][0]["values"][&key] = form["rubric"].take();
                    form["rubric"] = json!({"from-input":key});
                }
                if check["optional"] == true {
                    form["optional"] = json!(true);
                }
                if check["source"] == "legacy-input" {
                    contract["inputs"][0]["expected"] = form;
                } else {
                    forms.push(form);
                }
            }
            let mut row = json!({"name":format!("row-{j}"),"threshold":0.5,"postconditions":forms});
            if case["slack"] != 0 {
                row["optional-slack"] = case["slack"].clone();
            }
            contract["criteria"].as_array_mut().unwrap().push(row);
        }
        documents.push((format!("order_{i}"), contract));
    }
    for (name, doc) in documents {
        let path = out.join(format!("choice_{name}.yaml"));
        fs::write(&path, doc.to_string()).map_err(|e| e.to_string())?;
        feotest_build::compile_with_bindings(
            &path,
            &service_path,
            &[Binding::factory(
                "fixture-desk",
                "crate::desk",
                &[("precision", Scalar::Number)],
            )],
        )?;
        fs::rename(
            out.join("feotest_contract.rs"),
            out.join(format!("choice_{name}.rs")),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn verify_admission(
    out: &std::path::Path,
    read: &impl Fn(&str) -> serde_json::Value,
) -> Result<(), String> {
    use feotest_build::Binding;
    use serde_json::json;
    for row in read("admission").as_array().unwrap() {
        let mut contract = read(if row["role"] == "qualification" {
            "qualification"
        } else {
            "contract"
        });
        let mut services = read("services");
        let questions =
            &mut services["services"]["reference-checker"]["configuration"]["questions"];
        match row["change"].as_str().unwrap() {
            "none" => (),
            "question-name" => {
                let q = questions
                    .as_object_mut()
                    .unwrap()
                    .remove("agreement")
                    .unwrap();
                questions["decision"] = q;
            }
            "route-labels" => {
                questions["agreement"]["labels"] =
                    json!({"billing": "Billing.", "account": "Accounts."});
                if row["role"] == "subject" {
                    contract["service"] = json!("reference-checker");
                    contract["criteria"] = json!([{"name":"contains-account","postconditions":[{"contains":"account"}]}]);
                }
            }
            "missing-label" => {
                questions["agreement"]["labels"]
                    .as_object_mut()
                    .unwrap()
                    .remove("fail");
            }
            "extra-label" => questions["agreement"]["labels"]["fourth"] = json!("Other."),
            "wrong-type" => questions["agreement"]["type"] = json!("number"),
            "unresolved" => contract["criteria"][0]["judge"] = json!("unknown"),
            "unbound" => {
                contract["inputs"][0]["values"]
                    .as_object_mut()
                    .unwrap()
                    .remove("reference");
            }
            unknown => return Err(format!("unknown admission vector {unknown}")),
        }
        let svc_path = out.join("admission-services.yaml");
        let doc_path = out.join("admission-contract.yaml");
        fs::write(&svc_path, services.to_string()).map_err(|e| e.to_string())?;
        fs::write(&doc_path, contract.to_string()).map_err(|e| e.to_string())?;
        let result = feotest_build::compile_with_bindings(
            &doc_path,
            &svc_path,
            &[Binding::factory("fixture-desk", "crate::desk", &[])],
        );
        if result.is_ok() != row["valid"].as_bool().unwrap() {
            return Err(format!("admission vector {}: {result:?}", row["id"]));
        }
    }
    Ok(())
}
