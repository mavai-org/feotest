use super::*;
use CriterionOutcome::{Fail, Pass};
pub const EXPECTED: [[CriterionOutcome; 1]; 2] = [[Pass], [Fail]];
pub fn retrieve(query: &str, _: &mut Cost) -> Result<String, feotest::model::InvokeError> {
    let evidence = match query {
        "When does the gallery open?" => {
            serde_json::json!({"answer":"The gallery opens at ten.","passages":{"hours":"Doors open at 10 am."}})
        }
        "When is entry free?" => {
            serde_json::json!({"answer":"Entry is free on Fridays.","passages":{"admission":"Tuesday admission is free."}})
        }
        _ => panic!("undeclared query"),
    };
    Ok(evidence.to_string())
}
pub fn run() {
    evaluate(generated::Contract, generated::inputs());
}
pub fn verify(records: &[Value]) {
    // A decisive failure skips later checks of the same criterion.
    assert_eq!(records.len(), 3);
    for (index, query, passage, answer) in [
        (
            0,
            "When does the gallery open?",
            serde_json::json!({"hours":"Doors open at 10 am."}),
            "The gallery opens at ten.",
        ),
        (
            2,
            "When is entry free?",
            serde_json::json!({"admission":"Tuesday admission is free."}),
            "Entry is free on Fridays.",
        ),
    ] {
        assert_eq!(records[index]["body"]["model"], "mock/grounding");
        assert!(
            messages(&records[index])[0]["content"]
                .as_str()
                .unwrap()
                .contains("retrieved passages support")
        );
        let request = envelope(&records[index]);
        assert_eq!(request["input"], query);
        let evidence: Value = serde_json::from_str(request["response"].as_str().unwrap()).unwrap();
        assert_eq!(
            evidence,
            serde_json::json!({"passages":passage,"answer":answer})
        );
    }
    assert_eq!(records[1]["body"]["model"], "mock/equivalence");
    assert_eq!(
        envelope(&records[1]),
        serde_json::json!({"input":"When does the gallery open?","response":"The gallery opens at ten.","rubric":"Opening time is 10 am."})
    );
}
