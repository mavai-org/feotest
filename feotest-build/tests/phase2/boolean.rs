//! Downstream witness for the oracle's unmodified boolean-comparison contract.
use feotest::{
    controls::{Cost, TokenLedger},
    criteria::Sample,
    model::InvokeError,
    service_contract::ServiceContract,
};

mod generated {
    include!(concat!(env!("OUT_DIR"), "/feotest_contract.rs"));
}
fn echo(text: &str, _: &mut Cost) -> Result<String, InvokeError> {
    Ok(text.to_owned())
}

fn main() {
    let inputs = generated::inputs();
    let criteria = generated::Contract.criteria();
    let response = r#"{"buildings":[{"isIncluded":true,"isInsured":true,"isOccupied":true},{"isIncluded":false,"isInsured":true}]}"#;
    for (input, document, expected) in [
        (0, response.to_owned(), true),
        (1, response.to_owned(), false),
        (
            1,
            response.replace("Occupied\":true", "Occupied\":false"),
            true,
        ),
        (
            0,
            response.replacen("Insured\":true", "Insured\":false", 1),
            false,
        ),
        (
            0,
            response.replace("Included\":true", "Included\":\"true\""),
            false,
        ),
        (0, "broken".to_owned(), false),
        (0, "{}".to_owned(), false),
    ] {
        let results = criteria
            .evaluate_sample(
                &Sample::new(&inputs[input], &document),
                &mut TokenLedger::new(),
            )
            .unwrap();
        assert_eq!(results[0].passed(), expected, "{input}: {document}");
    }
}
