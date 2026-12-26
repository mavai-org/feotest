use std::sync::atomic::{AtomicUsize, Ordering};

use feotest::{
    controls::{Cost, TokenLedger},
    criteria::Sample,
    model::{ContractViolation, InvokeError, Outcome},
    service_contract::ServiceContract,
};

mod generated {
    include!(concat!(env!("OUT_DIR"), "/feotest_contract.rs"));
}

static TRANSFORMS: AtomicUsize = AtomicUsize::new(0);

fn echo(input: &str, _: &mut Cost) -> Result<String, InvokeError> {
    Ok(input.to_owned())
}

fn tokenize(text: &String) -> Result<Vec<String>, ContractViolation> {
    TRANSFORMS.fetch_add(1, Ordering::SeqCst);
    if text.is_empty() {
        Err(ContractViolation::new("words", "no words"))
    } else {
        Ok(text.split_whitespace().map(str::to_owned).collect())
    }
}

fn two_words(words: &Vec<String>) -> Outcome {
    if words.len() == 2 {
        Ok(())
    } else {
        Err(ContractViolation::new("two-words", "expected two words"))
    }
}

fn main() {
    let contract = generated::Contract;
    let criteria = contract.criteria();
    let inputs = generated::inputs();
    for (ordinal, input) in inputs.iter().enumerate() {
        assert_eq!(
            contract.invoke(input, &mut Cost::new("test")).unwrap(),
            "same"
        );
        let response = "sunrise today".to_owned();
        let sample = Sample::new(input, &response);
        let result = criteria
            .evaluate_sample(&sample, &mut TokenLedger::new())
            .unwrap();
        assert_eq!(result[0].passed(), ordinal == 0);
    }
    assert_eq!(TRANSFORMS.load(Ordering::SeqCst), 2);
}
