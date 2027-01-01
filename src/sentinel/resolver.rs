//! Baseline resolution chain for sentinel-run probabilistic tests.
//!
//! For each probabilistic test whose configuration requires an external
//! baseline specification (EMPIRICAL origin), the sentinel resolves the
//! baseline through a fixed priority order:
//!
//! 1. **External source** — the operator-configured read location
//!    ([`baseline_source_from_env`]). Absent means "skip this step".
//! 2. **Embedded default** — a baseline baked into the binary at build
//!    time via [`crate::sentinel::include_baselines!`] or an equivalent
//!    mechanism.
//! 3. **Unresolvable** — [`BaselineResolutionError`] describing which
//!    stage failed. The sentinel runner converts this into a panic; a
//!    probabilistic test that requires a baseline and cannot resolve one
//!    is a misconfiguration, not a survivable runtime condition.

use core::fmt;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::spec::baseline::BaselineSpec;
use crate::spec::namer::CovariateProfile;
use crate::spec::{JudgeBindings, SpecResolveError, SpecResolver};

/// The environment variable that test mode reads to locate authoritative
/// baselines.
pub const SOURCE_ENV_VAR: &str = "FEOTEST_BASELINE_SOURCE";

/// The environment variable measure mode writes to.
pub const OUTPUT_ENV_VAR: &str = "FEOTEST_BASELINE_OUTPUT";

/// Returns the configured baseline-source directory, if any.
///
/// Accepts a bare filesystem path or a `file://` URI. Other URI schemes
/// return `None` — the caller then treats the source as unconfigured and
/// falls back to embedded defaults.
#[must_use]
pub fn baseline_source_from_env() -> Option<PathBuf> {
    std::env::var_os(SOURCE_ENV_VAR).and_then(|raw| parse_file_location(raw.to_str()?))
}

/// Returns the configured baseline-output location, if any.
#[must_use]
pub fn baseline_output_from_env() -> Option<String> {
    std::env::var_os(OUTPUT_ENV_VAR).and_then(|raw| raw.into_string().ok())
}

/// Parses a bare path or `file://` URI into an absolute path. Unsupported
/// schemes return `None`.
pub(crate) fn parse_file_location(raw: &str) -> Option<PathBuf> {
    if let Some(rest) = raw.strip_prefix("file://") {
        return Some(PathBuf::from(rest));
    }
    if raw.contains("://") {
        return None;
    }
    Some(PathBuf::from(raw))
}

/// Inputs for one baseline lookup.
pub struct BaselineQuery<'a> {
    /// Stable name of the owning spec (matches `Sentinel::name()`).
    pub spec_name: &'a str,
    /// Stable name of the test method.
    pub method_name: &'a str,
    /// Covariate profile the test is currently exercising.
    pub covariate_profile: &'a CovariateProfile,
    /// Use-case identifier — baseline filenames are keyed by this.
    pub service_contract_id: &'a str,
}

/// Embedded-baseline registry lookup surface.
///
/// Production code uses [`crate::sentinel::embedded::registry`]; tests
/// typically substitute an in-memory fake.
pub trait EmbeddedBaselineLookup {
    /// Returns a baseline matching the query if one is baked in.
    fn lookup(&self, query: &BaselineQuery<'_>) -> Option<BaselineSpec>;

    /// Multi-record registries must keep searching past ineligible assignments.
    /// Single-record implementations can use this default.
    fn lookup_matching(
        &self,
        query: &BaselineQuery<'_>,
        accepts: &mut dyn FnMut(&BaselineSpec) -> bool,
    ) -> Option<BaselineSpec> {
        self.lookup(query).filter(accepts)
    }
}

impl BaselineQuery<'_> {
    /// Select from disk, then embedded defaults, using the active contract's
    /// complete identity. Derive assignments from the declaration before sampling.
    ///
    /// # Errors
    /// Fails if no candidate proves the expected identity or the source is unreadable.
    pub fn resolve_for_contract(
        &self,
        external_source: Option<&Path>,
        embedded: &dyn EmbeddedBaselineLookup,
        service: &str,
        inputs_identity: String,
        assignments: JudgeBindings,
        decisions: BTreeMap<String, serde_json::Value>,
    ) -> Result<BaselineSpec, BaselineResolutionError> {
        let resolver = SpecResolver::with_dir(external_source.unwrap_or_else(|| Path::new(".")))
            .for_contract(
                service,
                inputs_identity,
                self.covariate_profile,
                assignments,
                decisions,
            );
        self.resolve(external_source, embedded, &resolver, &|spec| {
            resolver.check(self.service_contract_id, spec, &[])
        })
    }

    // The profile-only interface has no active sites, service or input identity.
    // It is solely for historical, unjudged, name-based lookups.
    pub(super) fn historical(&self, spec: &BaselineSpec) -> bool {
        spec.schema_version == BaselineSpec::SCHEMA_VERSION
            && spec.service_contract_id == self.service_contract_id
            && spec.judge_bindings.is_none()
            && spec.decision_judge_identity.is_empty()
            && !spec.covariates.keys().any(|key| key.starts_with("judge:"))
            && !self
                .covariate_profile
                .entries()
                .iter()
                .any(|(key, _)| key.starts_with("judge:"))
            && self.covariate_profile.matches_assessment(&spec.covariates)
    }

    fn resolve(
        &self,
        external_source: Option<&Path>,
        embedded: &dyn EmbeddedBaselineLookup,
        resolver: &SpecResolver,
        check: &dyn Fn(&BaselineSpec) -> Result<(), &'static str>,
    ) -> Result<BaselineSpec, BaselineResolutionError> {
        let mut rejection = None;
        let mut mismatch = None;
        let mut accepts = |spec: &BaselineSpec| match check(spec) {
            Ok(()) => true,
            Err(detail) => {
                mismatch.get_or_insert(detail);
                false
            }
        };

        if let Some(path) = external_source {
            let explicit = path.is_file();
            let result = if explicit {
                resolver
                    .resolve_path(self.service_contract_id, path)
                    .map(Some)
            } else {
                resolver
                    .discover(self.service_contract_id, &[])
                    .map(|(candidates, _)| {
                        candidates
                            .into_iter()
                            .map(|candidate| candidate.spec)
                            .find(&mut accepts)
                    })
            };
            match result {
                Ok(None) => {}
                Ok(Some(spec)) => {
                    check(&spec).map_err(|detail| self.rejected(detail))?;
                    return Ok(spec);
                }
                Err(SpecResolveError::NotFound { source, .. })
                    if !explicit && source.kind() == std::io::ErrorKind::NotFound => {}
                Err(SpecResolveError::NotFound { source, .. }) => {
                    return Err(BaselineResolutionError::ExternalStoreUnreachable {
                        spec_name: self.spec_name.to_owned(),
                        method_name: self.method_name.to_owned(),
                        detail: source.to_string(),
                    });
                }
                Err(SpecResolveError::Integrity { source, .. }) => {
                    return Err(BaselineResolutionError::ExternalStoreMalformed {
                        spec_name: self.spec_name.to_owned(),
                        method_name: self.method_name.to_owned(),
                        covariate_profile: format_profile(self.covariate_profile),
                        detail: source.to_string(),
                    });
                }
                Err(SpecResolveError::Selection { source, .. }) => {
                    rejection = Some(self.rejected(&source.to_string()));
                }
            }
        }
        // Recheck even a custom registry that ignores its predicate.
        if let Some(spec) = embedded.lookup_matching(self, &mut accepts) {
            check(&spec).map_err(|detail| self.rejected(detail))?;
            return Ok(spec);
        }
        Err(rejection
            .or_else(|| mismatch.map(|detail| self.rejected(detail)))
            .unwrap_or_else(|| BaselineResolutionError::EmbeddedDefaultMissing {
                spec_name: self.spec_name.to_owned(),
                method_name: self.method_name.to_owned(),
                covariate_profile: format_profile(self.covariate_profile),
            }))
    }

    fn rejected(&self, detail: &str) -> BaselineResolutionError {
        BaselineResolutionError::Ineligible {
            spec_name: self.spec_name.into(),
            method_name: self.method_name.into(),
            detail: detail.into(),
        }
    }
}

/// Historical name-based lookup. Use [`BaselineQuery::resolve_for_contract`]
/// for v2 or judged contracts. A profile alone cannot prove site assignments.
///
/// # Errors
/// Returns an error if the source cannot be read or no historical record matches.
pub fn resolve_baseline(
    query: &BaselineQuery<'_>,
    external_source: Option<&Path>,
    embedded: &dyn EmbeddedBaselineLookup,
) -> Result<BaselineSpec, BaselineResolutionError> {
    let resolver = SpecResolver::with_dir(external_source.unwrap_or_else(|| Path::new(".")))
        .for_profile(query.covariate_profile);
    query.resolve(external_source, embedded, &resolver, &|spec| {
        query
            .historical(spec)
            .then_some(())
            .ok_or("binding proof required; use resolve_for_contract")
    })
}

/// Generated Sentinel methods check a boolean result on the single default input.
/// Run and check must enforce the same unjudged declaration and input corpus.
///
/// # Errors
/// Returns an error when the paired measurement cannot be verified.
#[doc(hidden)]
pub fn resolve_marker_baseline(
    spec_name: &str,
    method_name: &str,
    source: Option<&Path>,
    embedded: &dyn EmbeddedBaselineLookup,
) -> Result<BaselineSpec, BaselineResolutionError> {
    let id = format!("{spec_name}.{method_name}");
    BaselineQuery {
        spec_name,
        method_name,
        service_contract_id: &id,
        covariate_profile: &CovariateProfile::empty(),
    }
    .resolve_for_contract(
        source,
        embedded,
        &id,
        crate::spec::identity::fingerprint(&[serde_json::json!("default")]),
        JudgeBindings::declared(Vec::new()),
        BTreeMap::new(),
    )
}

fn format_profile(profile: &CovariateProfile) -> String {
    if profile.is_empty() {
        return "(empty)".to_owned();
    }
    profile
        .entries()
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Structured failure from the baseline resolver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaselineResolutionError {
    /// Candidates existed but did not prove the requested identity.
    Ineligible {
        spec_name: String,
        method_name: String,
        detail: String,
    },
    /// The external source was configured but could not be accessed.
    ExternalStoreUnreachable {
        spec_name: String,
        method_name: String,
        detail: String,
    },
    /// The external source returned a file that did not parse as a valid
    /// baseline YAML document.
    ExternalStoreMalformed {
        spec_name: String,
        method_name: String,
        covariate_profile: String,
        detail: String,
    },
    /// Neither the external source (if any) nor the embedded registry
    /// yielded a matching baseline.
    EmbeddedDefaultMissing {
        spec_name: String,
        method_name: String,
        covariate_profile: String,
    },
}

impl fmt::Display for BaselineResolutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ineligible {
                spec_name,
                method_name,
                detail,
            } => write!(
                f,
                "baseline resolution failed for {spec_name}.{method_name}: {detail}"
            ),
            Self::ExternalStoreUnreachable {
                spec_name,
                method_name,
                detail,
            } => write!(
                f,
                "baseline resolution failed for {spec_name}.{method_name}: \
                 external source unreachable ({detail}). Check {SOURCE_ENV_VAR}."
            ),
            Self::ExternalStoreMalformed {
                spec_name,
                method_name,
                covariate_profile,
                detail,
            } => write!(
                f,
                "baseline resolution failed for {spec_name}.{method_name} \
                 [covariate: {covariate_profile}]: external store returned a \
                 malformed baseline ({detail})"
            ),
            Self::EmbeddedDefaultMissing {
                spec_name,
                method_name,
                covariate_profile,
            } => write!(
                f,
                "baseline resolution failed for {spec_name}.{method_name} \
                 [covariate: {covariate_profile}]: no embedded default \
                 baseline present. This indicates a tampered binary or a \
                 build step that skipped its baseline-invariant check."
            ),
        }
    }
}

impl std::error::Error for BaselineResolutionError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::baseline::{
        ExecutionBlock, RequirementsBlock, StatisticsBlock, SuccessRateBlock,
    };
    use std::collections::HashMap;

    fn sample_baseline(service_contract_id: &str) -> BaselineSpec {
        let mut spec = BaselineSpec::new(
            service_contract_id,
            "2026-04-22T00:00:00Z",
            ExecutionBlock {
                samples_planned: 100,
                samples_executed: 100,
                termination_reason: Some("COMPLETED".to_owned()),
                budget_owner: None,
            },
            RequirementsBlock {
                min_pass_rate: 0.90,
            },
            StatisticsBlock {
                success_rate: SuccessRateBlock {
                    observed: 0.95,
                    standard_error: 0.02,
                    confidence_interval95: [0.90, 0.98],
                },
                successes: 95,
                failures: 5,
                undecided: 0,
                failure_distribution: None,
                latency_distribution: None,
                per_criterion: None,
            },
        );
        spec.inputs_identity = "test-corpus".into();
        spec
    }

    /// Writes a fingerprinted baseline to the given directory using the
    /// same serialisation `SpecResolver` does for production writes.
    fn write_baseline(dir: &Path, spec: &BaselineSpec) {
        SpecResolver::with_dir(dir)
            .write(spec, &[], &CovariateProfile::empty())
            .expect("write fingerprinted baseline");
    }

    struct FakeEmbedded {
        entries: HashMap<String, BaselineSpec>,
    }

    impl FakeEmbedded {
        fn empty() -> Self {
            Self {
                entries: HashMap::new(),
            }
        }

        fn with(spec_name: &str, method_name: &str, baseline: BaselineSpec) -> Self {
            let mut entries = HashMap::new();
            entries.insert(format!("{spec_name}::{method_name}"), baseline);
            Self { entries }
        }
    }

    impl EmbeddedBaselineLookup for FakeEmbedded {
        fn lookup(&self, query: &BaselineQuery<'_>) -> Option<BaselineSpec> {
            self.entries
                .get(&format!("{}::{}", query.spec_name, query.method_name))
                .cloned()
        }
    }

    #[test]
    fn empty_chain_returns_embedded_default_missing() {
        let profile = CovariateProfile::empty();
        let query = BaselineQuery {
            spec_name: "my_spec",
            method_name: "my_test",
            covariate_profile: &profile,
            service_contract_id: "my_spec.my_test",
        };
        let err = resolve_baseline(&query, None, &FakeEmbedded::empty())
            .expect_err("empty chain must fail");
        let BaselineResolutionError::EmbeddedDefaultMissing {
            spec_name,
            method_name,
            ..
        } = err
        else {
            panic!("unexpected error variant");
        };
        assert_eq!(spec_name, "my_spec");
        assert_eq!(method_name, "my_test");
    }

    #[test]
    fn embedded_default_used_when_no_external_source() {
        let profile = CovariateProfile::empty();
        let query = BaselineQuery {
            spec_name: "my_spec",
            method_name: "my_test",
            covariate_profile: &profile,
            service_contract_id: "my_spec.my_test",
        };
        let embedded = FakeEmbedded::with("my_spec", "my_test", sample_baseline("my_spec.my_test"));
        let resolved = resolve_baseline(&query, None, &embedded).expect("embedded hit");
        assert_eq!(resolved.service_contract_id, "my_spec.my_test");
    }

    #[test]
    fn external_source_takes_precedence_over_embedded_default() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let profile = CovariateProfile::empty();
        let service_contract_id = "primary";
        let external = sample_baseline(service_contract_id);
        write_baseline(tmp.path(), &external);

        let query = BaselineQuery {
            spec_name: "my_spec",
            method_name: "my_test",
            covariate_profile: &profile,
            service_contract_id,
        };
        // Populate embedded with a baseline that carries a *different* use
        // case id so we can assert which one was returned.
        let fallback = sample_baseline("embedded-fallback");
        let embedded = FakeEmbedded::with("my_spec", "my_test", fallback);

        let resolved = resolve_baseline(&query, Some(tmp.path()), &embedded).expect("external hit");
        assert_eq!(
            resolved.service_contract_id, "primary",
            "external source must win over embedded default"
        );
    }

    #[test]
    fn external_malformed_file_surfaces_malformed_error() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let profile = CovariateProfile::empty();
        let service_contract_id = "malformed_case";
        // Write a file matching the sanitized-name-plus-dash prefix convention
        // SpecResolver uses, but whose YAML does not pass fingerprint verification.
        std::fs::write(
            tmp.path().join("malformed_case-00000000.yaml"),
            "schemaVersion: feotest-spec-1\nuseCaseId: malformed_case\n",
        )
        .expect("write");

        let query = BaselineQuery {
            spec_name: "my_spec",
            method_name: "my_test",
            covariate_profile: &profile,
            service_contract_id,
        };
        let err = resolve_baseline(&query, Some(tmp.path()), &FakeEmbedded::empty())
            .expect_err("malformed YAML must not silently fall through");
        assert!(
            matches!(err, BaselineResolutionError::ExternalStoreMalformed { .. }),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn external_miss_falls_back_to_embedded() {
        let tmp = tempfile::tempdir().expect("tempdir");
        // Directory exists but contains nothing.
        let profile = CovariateProfile::empty();
        let service_contract_id = "missing_from_disk";
        let query = BaselineQuery {
            spec_name: "my_spec",
            method_name: "my_test",
            covariate_profile: &profile,
            service_contract_id,
        };
        let embedded =
            FakeEmbedded::with("my_spec", "my_test", sample_baseline(service_contract_id));
        let resolved =
            resolve_baseline(&query, Some(tmp.path()), &embedded).expect("embedded fallback");
        assert_eq!(resolved.service_contract_id, service_contract_id);
    }

    #[test]
    fn parse_file_location_bare_path() {
        assert_eq!(
            parse_file_location("/tmp/baselines"),
            Some(PathBuf::from("/tmp/baselines"))
        );
    }

    #[test]
    fn parse_file_location_file_scheme() {
        assert_eq!(
            parse_file_location("file:///tmp/baselines"),
            Some(PathBuf::from("/tmp/baselines"))
        );
    }

    #[test]
    fn parse_file_location_unsupported_scheme_returns_none() {
        assert_eq!(parse_file_location("s3://bucket/baselines"), None);
    }

    #[test]
    fn error_display_mentions_stage_and_components() {
        let err = BaselineResolutionError::EmbeddedDefaultMissing {
            spec_name: "payments".to_owned(),
            method_name: "check_pass_rate".to_owned(),
            covariate_profile: "(empty)".to_owned(),
        };
        let s = err.to_string();
        assert!(s.contains("payments"));
        assert!(s.contains("check_pass_rate"));
        assert!(s.contains("(empty)"));
    }
}
