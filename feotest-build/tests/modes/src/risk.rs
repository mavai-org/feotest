//! Compile the unmodified family declarations and exercise their measured decisions.
use super::*;
use feotest::{
    latency::Percentile,
    verdict::{RuleEvidence, Verdict},
};
use std::path::Path;

mod claims {
    include!(concat!(env!("OUT_DIR"), "/provenance-and-claims.rs"));
}
mod mixed {
    include!(concat!(env!("OUT_DIR"), "/zero-failures-mixed.rs"));
}
mod explicit {
    include!(concat!(env!("OUT_DIR"), "/latency-explicit.rs"));
}
mod empirical {
    include!(concat!(env!("OUT_DIR"), "/latency-empirical.rs"));
}

pub fn respond(text: &str, _: &mut Cost) -> Result<String, InvokeError> {
    Ok(if text.contains("refund") {
        "RF-12345678 refund confirmed"
    } else {
        "category: billing"
    }
    .into())
}

fn assess<C: ServiceContract<Input = String, Output = String>>(
    make: fn() -> C,
    inputs: &[String],
    directory: &Path,
) -> feotest::verdict::VerdictRecord
where
    C: 'static,
{
    let measured = MeasureExperiment::builder()
        .service_contract_id(make().id())
        .service_contract(make)
        .inputs(inputs)
        .samples(512)
        .baseline_dir(directory.join(make().id()))
        .build()
        .run();
    let persisted =
        BaselineSpec::from_yaml(&std::fs::read_to_string(measured.spec_path().unwrap()).unwrap())
            .unwrap();
    assert_eq!(persisted.confidence_level, make().test_confidence());
    for row in persisted
        .statistics
        .per_criterion
        .as_ref()
        .unwrap()
        .values()
    {
        if let Some(marker) = &row.normative_judgement {
            assert_eq!(marker.confidence, persisted.confidence_level);
        }
    }
    let criteria = make().criteria();
    if let Some(rate) = criteria.design_alternative_of("no-worse-than-measured") {
        let confidence = criteria
            .confidence_of("no-worse-than-measured")
            .unwrap_or(make().test_confidence());
        let alpha = feotest::statistics::rules::alpha_from_confidence(confidence);
        let required =
            feotest::statistics::risk_driven_sizing::resolved_sizing(512, 512, rate, alpha, 0.80)
                .unwrap()
                .required_samples();
        let normative_rate = match make().id() {
            "payment-meets-its-published-bar" => 0.99,
            "refund-confirmation-is-safe-and-useful" => 0.9,
            id => panic!("unexpected authored claim in {id}"),
        };
        let minimum = feotest::statistics::compliance::minimum_feasible_samples(
            normative_rate,
            feotest::statistics::rules::alpha_from_confidence(make().test_confidence()),
        );
        let derived = ProbabilisticTest::for_contract(make())
            .inputs(inputs)
            .baseline_spec(persisted.clone())
            .disable_early_termination()
            .run();
        let rows = derived.verdict_record().functional_assessment().criteria();
        assert_eq!(rows[1].total(), required.max(minimum));
        assert_eq!(rows[1].verdict(), Verdict::Pass);
    }
    let result = ProbabilisticTest::for_contract(make())
        .inputs(inputs)
        .samples(256)
        .baseline_spec(persisted)
        .disable_early_termination()
        .run();
    result.verdict_record().clone()
}

pub fn verify(directory: &Path) {
    for (record, default, confidence, rate) in [
        (
            assess(|| claims::Contract, &claims::inputs(), directory),
            0.9,
            0.99,
            0.9,
        ),
        (
            assess(|| mixed::Contract, &mixed::inputs(), directory),
            0.95,
            0.95,
            0.85,
        ),
    ] {
        assert_eq!(record.confidence_level(), Some(default));
        let rows = record.functional_assessment().criteria();
        assert_eq!(
            rows[0].statistical_analysis().unwrap().confidence_level(),
            default
        );
        assert_eq!(rows[0].verdict(), Verdict::Pass);
        let analysis = rows[1].statistical_analysis().unwrap();
        assert_eq!(analysis.confidence_level(), confidence);
        let RuleEvidence::Regression(evidence) = analysis.evidence() else {
            panic!("expected regression evidence")
        };
        assert_eq!(evidence.design_alternative_rate, Some(rate));
        assert!(evidence.resolved_test_power.is_some());
        assert_eq!(rows[1].verdict(), Verdict::Pass);
        if default == 0.9 {
            assert_eq!(
                rows[0].contract_ref(),
                Some("Payment Provider SLA v2.0 §4.1")
            );
        } else {
            assert_eq!(rows.len(), 3);
            assert!(rows[2].mode().is_observational());
            assert_eq!(rows[2].verdict(), Verdict::Pass);
        }
    }
    let commitment = explicit::Contract.latency().unwrap();
    assert_eq!(
        commitment.threshold_origin,
        Some(feotest::model::ThresholdOrigin::Slo)
    );
    assert_eq!(commitment.contract_ref, Some("Payments SLO 2026 §2"));
    let result = assess(|| explicit::Contract, &explicit::inputs(), directory);
    assert_eq!(
        result.latency().unwrap().contract_ref,
        commitment.contract_ref
    );
    let evaluations = result.latency().unwrap().evaluations();
    assert_eq!(evaluations.len(), 3);
    for (e, (p, ms)) in evaluations.iter().zip([
        (Percentile::P50, 200),
        (Percentile::P95, 500),
        (Percentile::P99, 1500),
    ]) {
        assert_eq!(e.percentile(), p);
        assert_eq!(e.threshold(), Some(std::time::Duration::from_millis(ms)));
        assert_eq!(e.confidence(), 0.9);
        assert!(e.within_threshold().is_some());
        assert_eq!(
            e.decision_rule(),
            feotest::statistics::rules::DecisionRule::LatencyComplianceExactBinomial
        );
    }
    let result = assess(|| empirical::Contract, &empirical::inputs(), directory);
    let evaluations = result.latency().unwrap().evaluations();
    assert_eq!(evaluations.len(), 2);
    for (e, p) in evaluations.iter().zip([Percentile::P95, Percentile::P99]) {
        assert_eq!(e.percentile(), p);
        assert_eq!(e.confidence(), 0.95);
        assert!(e.observed().is_some());
        assert!(e.threshold().is_some());
        assert_eq!(
            e.decision_rule(),
            feotest::statistics::rules::DecisionRule::LatencyPrecedence
        );
    }
}
