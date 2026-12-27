use feotest::{
    controls::{Cost, TokenLedger},
    criteria::Sample,
    service_contract::ServiceContract,
};

mod advisor {
    include!(concat!(env!("OUT_DIR"), "/feotest_contract.rs"));
}

fn main() {
    let endpoint = std::env::var("MAVAI_LLM_ENDPOINT").expect("run the offline integration test");
    endpoint
        .strip_prefix("http://127.0.0.1:")
        .and_then(|s| s.strip_suffix("/v1/chat/completions"))
        .and_then(|port| port.parse::<u16>().ok())
        .expect("this example requires a local mock server");

    let contract = advisor::Contract::new();
    let criteria = contract.criteria();
    for question in advisor::inputs() {
        println!("{question}");
        let answer = contract
            .invoke(&question, &mut Cost::new(contract.service_name()))
            .unwrap();
        let sample = Sample::new(&question, &answer).judged_input(contract.judged_input(&question));
        for result in criteria
            .evaluate_sample(&sample, &mut TokenLedger::new())
            .unwrap()
            .iter()
        {
            println!("  {}: {:?}", result.criterion(), result.outcome());
        }
    }
}
