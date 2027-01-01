//! Assignment proof is required at both Sentinel baseline sources.
use feotest::sentinel::{
    BaselineQuery, DefaultEmbeddedRegistry, EmbeddedBaseline, EmbeddedBaselineLookup,
    resolve_baseline,
};
use feotest::spec::{BaselineSpec, CovariateProfile};
use std::fs;

const REFERENCE: &str = include_str!("fixtures/baseline-v2/exports/file.yaml");
const SWAP: &str = include_str!("fixtures/baseline-v2/exports/file-swap.yaml");

fn profile(spec: &BaselineSpec) -> CovariateProfile {
    spec.covariates
        .iter()
        .fold(CovariateProfile::builder(), |b, (k, v)| b.put(k, v))
        .build()
}

fn query<'a>(spec: &'a BaselineSpec, profile: &'a CovariateProfile) -> BaselineQuery<'a> {
    BaselineQuery {
        spec_name: "pair",
        method_name: "test",
        covariate_profile: profile,
        service_contract_id: &spec.service_contract_id,
    }
}

struct Fixed(Option<BaselineSpec>);
impl EmbeddedBaselineLookup for Fixed {
    fn lookup(&self, _: &BaselineQuery<'_>) -> Option<BaselineSpec> {
        self.0.clone()
    }
}

#[test]
fn profile_alone_cannot_select_external_judged_record() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("first.yaml"), SWAP).unwrap();
    fs::write(dir.path().join("second.yaml"), REFERENCE).unwrap();
    let current = BaselineSpec::from_yaml(REFERENCE).unwrap();
    assert!(
        resolve_baseline(
            &query(&current, &profile(&current)),
            Some(dir.path()),
            &Fixed(None)
        )
        .is_err()
    );
}

#[test]
fn profile_alone_cannot_select_embedded_judged_record() {
    let current = BaselineSpec::from_yaml(REFERENCE).unwrap();
    let embedded = Fixed(Some(BaselineSpec::from_yaml(SWAP).unwrap()));
    assert!(resolve_baseline(&query(&current, &profile(&current)), None, &embedded).is_err());
}

inventory::submit! { EmbeddedBaseline {spec_name:"pair", method_name:"test", yaml:REFERENCE} }
inventory::submit! { EmbeddedBaseline {spec_name:"pair", method_name:"test", yaml:SWAP} }
inventory::submit! { EmbeddedBaseline {spec_name:"pair", method_name:"test", yaml:"not: ["} }

fn resolve(
    current: &BaselineSpec,
    source: Option<&std::path::Path>,
    registry: &dyn EmbeddedBaselineLookup,
) -> Result<BaselineSpec, feotest::sentinel::BaselineResolutionError> {
    query(current, &profile(current)).resolve_for_contract(
        source,
        registry,
        &current.service_name,
        current.inputs_identity.clone(),
        current.judge_bindings.clone().unwrap(),
        current.decision_judge_identity.clone(),
    )
}

#[test]
fn both_orders_match_on_disk_and_in_inventory_before_sizing() {
    for (expected, other, count) in [(REFERENCE, SWAP, 100), (SWAP, REFERENCE, 1000)] {
        let current = BaselineSpec::from_yaml(expected).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let wrong = dir.path().join("0-wrong.yaml");
        fs::write(&wrong, other).unwrap();
        let correct = dir.path().join("1-right.yaml");
        fs::write(&correct, expected).unwrap();
        let selected = resolve(&current, Some(dir.path()), &DefaultEmbeddedRegistry).unwrap();
        assert_eq!(selected.source_path.as_deref(), Some(correct.as_path()));
        assert_eq!(selected.execution.samples_executed, count);
        let error = resolve(&current, Some(&wrong), &DefaultEmbeddedRegistry).unwrap_err();
        assert!(error.to_string().contains("binding-mismatch"), "{error}");
        fs::remove_file(&correct).unwrap();
        assert!(resolve(&current, Some(dir.path()), &Fixed(None)).is_err());
        for source in [None, Some(dir.path())] {
            let selected = resolve(&current, source, &DefaultEmbeddedRegistry).unwrap();
            assert_eq!(selected.judge_bindings, current.judge_bindings);
            assert_eq!(selected.execution.samples_executed, count);
            assert!(selected.source_path.is_none());
        }
        let embedded = Fixed(Some(BaselineSpec::from_yaml(other).unwrap()));
        assert!(
            resolve(&current, None, &embedded)
                .unwrap_err()
                .to_string()
                .contains("binding-mismatch")
        );
    }
}

#[test]
fn embedded_eligibility_includes_service_inputs_assessment_revision_and_proof() {
    let current =
        BaselineSpec::from_yaml(include_str!("fixtures/baseline-v2/choice.yaml")).unwrap();
    let registry = Fixed(Some(current.clone()));
    assert!(resolve(&current, None, &registry).is_ok());
    let mut wrong_service = current.clone();
    wrong_service.service_name.push_str("-other");
    let mut wrong_inputs = current.clone();
    wrong_inputs.inputs_identity.push('a');
    for other in [wrong_service, wrong_inputs] {
        assert!(resolve(&current, None, &Fixed(Some(other))).is_err());
    }
    for yaml in [
        include_str!("fixtures/baseline-v2/differentAssessment.yaml"),
        include_str!("fixtures/baseline-v2/differentRevision.yaml"),
        include_str!("fixtures/baseline-v2/unresolved.yaml"),
    ] {
        let other = BaselineSpec::from_yaml(yaml).unwrap();
        assert!(resolve(&current, None, &Fixed(Some(other))).is_err());
    }
    let unjudged =
        BaselineSpec::from_yaml(include_str!("fixtures/baseline-v2/empty.yaml")).unwrap();
    let legacy = BaselineSpec::from_yaml(include_str!("fixtures/baseline-v2/legacy.yaml")).unwrap();
    assert!(resolve(&unjudged, None, &Fixed(Some(legacy))).is_err());
}

#[test]
fn registry_cannot_bypass_binding_checks() {
    struct Permissive;
    impl EmbeddedBaselineLookup for Permissive {
        fn lookup(&self, _: &BaselineQuery<'_>) -> Option<BaselineSpec> {
            Some(BaselineSpec::from_yaml(SWAP).unwrap())
        }
        fn lookup_matching(
            &self,
            q: &BaselineQuery<'_>,
            _: &mut dyn FnMut(&BaselineSpec) -> bool,
        ) -> Option<BaselineSpec> {
            self.lookup(q)
        }
    }
    let current = BaselineSpec::from_yaml(REFERENCE).unwrap();
    assert!(resolve(&current, None, &Permissive).is_err());
}

#[test]
fn historical_lookup_skips_v2_before_selecting_unjudged_v1() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = include_str!("fixtures/baseline-v2/legacy.yaml");
    let current = include_str!("fixtures/baseline-v2/empty.yaml");
    let spec = BaselineSpec::from_yaml(legacy).unwrap();
    let profile = profile(&spec);
    let q = query(&spec, &profile);
    let embedded = Fixed(Some(spec.clone()));
    let right = dir.path().join("1-legacy.yaml");
    fs::write(&right, legacy).unwrap();
    for name in ["0-modern.yaml", "2-modern.yaml"] {
        let wrong = dir.path().join(name);
        fs::write(&wrong, current).unwrap();
        assert_eq!(
            resolve_baseline(&q, Some(dir.path()), &embedded)
                .unwrap()
                .source_path
                .as_ref(),
            Some(&right)
        );
        assert!(resolve_baseline(&q, Some(&wrong), &embedded).is_err());
        fs::remove_file(wrong).unwrap();
    }
    fs::remove_file(right).unwrap();
    fs::write(dir.path().join("only-modern.yaml"), current).unwrap();
    assert!(
        resolve_baseline(&q, Some(dir.path()), &embedded)
            .unwrap()
            .source_path
            .is_none()
    );
}
