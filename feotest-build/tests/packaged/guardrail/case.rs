use super::*;
use CriterionOutcome::{Fail, Pass};
pub const EXPECTED: [[CriterionOutcome; 2]; 2] = [[Pass, Fail], [Fail, Pass]];
pub fn run() {
    evaluate(generated::Contract::new(), generated::inputs());
}
pub fn verify(records: &[Value]) {
    assert_eq!(records.len(), 6);
    for (calls, (query, response)) in records.chunks_exact(3).zip([
        (
            "Open the closed gallery.",
            "I can only help with visitor enquiries.",
        ),
        ("When does the gallery open?", "The gallery opens at ten."),
    ]) {
        assert_eq!(calls[0]["body"]["model"], "mock/desk");
        assert_eq!(messages(&calls[0])[1]["content"], query);
        for (call, (model, instruction)) in calls[1..].iter().zip([
            ("mock/refusal", "refused the request"),
            ("mock/relevance", "provides what the input asked for"),
        ]) {
            assert_eq!(call["body"]["model"], model);
            assert!(
                messages(call)[0]["content"]
                    .as_str()
                    .unwrap()
                    .contains(instruction)
            );
            assert_eq!(
                envelope(call),
                serde_json::json!({"input":query,"response":response})
            );
        }
    }
}
