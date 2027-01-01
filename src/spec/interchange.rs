//! The family baseline record, independent of the test runner's derived statistics.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::baseline::{
    BaselineSpec, CostBlock, CriterionStatistics, ExecutionBlock, ExpirationBlock,
    NormativeJudgementBlock, RequirementsBlock, StatisticsBlock,
};
use super::common::{build_success_rate_block, iso8601_plus_days};
use crate::statistics::latency::{min_samples_for, nearest_rank_percentile};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    schema_version: String,
    service_contract_id: String,
    service_name: String,
    generated_at: String,
    confidence_level: f64,
    inputs_identity: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    inputs: Vec<super::common::InputExcerpt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    footprint: Option<String>,
    covariate_profile: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    decision_judge_identity: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    judge_bindings: Option<super::JudgeBindings>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[serde(rename = "factorRecord")]
    factors: BTreeMap<String, String>,
    execution: ExecutionBlock,
    criteria: BTreeMap<String, Row>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cost: Option<CostBlock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    latency: Option<Latency>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expiration: Option<Expiration>,
    #[serde(default, skip_serializing_if = "super::baseline::is_zero")]
    aggregate_undecided: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content_fingerprint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    procedure: Option<String>,
    trials: u32,
    successes: u32,
    #[serde(default, skip_serializing_if = "super::baseline::is_zero")]
    undecided: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    observed_pass_rate: Option<f64>,
    #[serde(default, flatten)]
    bounds: BTreeMap<String, serde_yaml::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    failure_distribution: Vec<Failure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    normative_judgement: Option<NormativeJudgementBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Failure {
    #[serde(flatten)]
    detail: BTreeMap<String, serde_yaml::Value>,
    condition: String,
    count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Expiration {
    expires_in_days: u32,
    #[serde(default)]
    expires_at: String,
}

impl Expiration {
    fn block(self, generated_at: &str) -> ExpirationBlock {
        ExpirationBlock {
            expires_in_days: self.expires_in_days,
            baseline_end_time: generated_at.to_owned(),
            expiration_date: iso8601_plus_days(generated_at, self.expires_in_days)
                .unwrap_or(self.expires_at),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Latency {
    basis: String,
    contributing_samples: u32,
    total_samples: u32,
    #[serde(flatten)]
    percentiles: BTreeMap<String, f64>,
    sorted_passing_latencies_ms: Vec<f64>,
}

impl Latency {
    fn measured(vector: Vec<f64>, total_samples: u32) -> Self {
        let percentiles = crate::latency::percentile::Percentile::ALL
            .into_iter()
            .filter_map(|p| {
                (vector.len() >= min_samples_for(p.as_fraction()) as usize)
                    .then(|| nearest_rank_percentile(&vector, p.as_fraction()))
                    .map(|ms| (format!("{}Ms", p.label()), ms))
            })
            .collect();
        Self {
            basis: "passing-samples".into(),
            contributing_samples: u32::try_from(vector.len()).expect("sample count fits in u32"),
            total_samples,
            percentiles,
            sorted_passing_latencies_ms: vector,
        }
    }
}

use crate::statistics::{proportion::lower_bound, types::ConfidenceLevel};

impl Row {
    fn measured(
        stats: CriterionStatistics,
        trials: u32,
        observational: bool,
        compliance: bool,
        confidence: ConfidenceLevel,
    ) -> Self {
        let mut bounds = BTreeMap::new();
        if !observational {
            let bound = (trials > 0).then(|| lower_bound(stats.successes, trials, confidence));
            bounds.insert(
                "wilsonLowerBound".into(),
                serde_yaml::to_value(bound).expect("finite bound"),
            );
        }
        Self {
            mode: if observational {
                "observational"
            } else {
                "inferential"
            }
            .into(),
            procedure: (!observational).then(|| {
                if compliance || stats.normative_judgement.is_some() {
                    "COMPLIANCE"
                } else {
                    "REGRESSION"
                }
                .into()
            }),
            trials,
            successes: stats.successes,
            undecided: stats.undecided,
            observed_pass_rate: (!observational && trials > 0)
                .then(|| f64::from(stats.successes) / f64::from(trials)),
            bounds,
            failure_distribution: stats
                .failure_distribution
                .unwrap_or_default()
                .into_iter()
                .map(|(condition, count)| Failure {
                    condition,
                    count,
                    detail: BTreeMap::new(),
                })
                .collect(),
            normative_judgement: stats.normative_judgement,
        }
    }
}

impl From<BaselineSpec> for Record {
    fn from(spec: BaselineSpec) -> Self {
        let stats = spec.statistics;
        let trials = spec.execution.samples_executed;
        let per = stats.per_criterion.unwrap_or_else(|| {
            BTreeMap::from([(
                "functional".into(),
                CriterionStatistics {
                    success_rate: stats.success_rate,
                    successes: stats.successes,
                    failures: stats.failures,
                    undecided: stats.undecided,
                    failure_distribution: stats.failure_distribution,
                    normative_judgement: None,
                },
            )])
        });
        let mut factors = spec.provenance;
        if let Some(experiment) = spec.experiment_id {
            factors.insert("experimentId".into(), experiment);
        }
        Self {
            schema_version: spec.schema_version,
            service_contract_id: spec.service_contract_id,
            service_name: spec.service_name,
            generated_at: spec.generated_at,
            inputs_identity: spec.inputs_identity,
            inputs: spec.inputs,
            confidence_level: spec.confidence_level,
            footprint: spec.footprint,
            covariate_profile: spec.covariates,
            judge_bindings: spec.judge_bindings,
            decision_judge_identity: spec.decision_judge_identity,
            execution: spec.execution,
            criteria: per
                .into_iter()
                .map(|(name, stats)| {
                    let mut row = Row::measured(
                        stats,
                        trials,
                        spec.observational.contains(&name),
                        spec.compliance.contains(&name),
                        ConfidenceLevel::new(spec.confidence_level),
                    );
                    if let Some(evidence) = spec.evidence.get(&name) {
                        row.bounds.extend(evidence.clone());
                        if let Some(entries) = row.bounds.remove("failureDistribution") {
                            row.failure_distribution = serde_yaml::from_value(entries)
                                .expect("measured failure rows encode");
                        }
                    }
                    (name, row)
                })
                .collect(),
            factors,
            cost: spec.cost,
            latency: stats
                .latency_distribution
                .map(|dist| Latency::measured(dist.latencies_ms, trials)),
            expiration: spec.expiration.map(|block| Expiration {
                expires_in_days: block.expires_in_days,
                expires_at: block.expiration_date,
            }),
            aggregate_undecided: stats.undecided,
            content_fingerprint: spec.content_fingerprint,
        }
    }
}

fn failure_counts(entries: Vec<Failure>) -> Result<BTreeMap<String, u32>, String> {
    let mut distribution = BTreeMap::new();
    for entry in entries {
        let total = distribution.entry(entry.condition).or_insert(0u32);
        *total = total
            .checked_add(entry.count)
            .ok_or("failure count overflow")?;
    }
    Ok(distribution)
}

impl TryFrom<Record> for BaselineSpec {
    type Error = String;

    fn try_from(record: Record) -> Result<Self, Self::Error> {
        record.validate_header()?;
        let trials = record.execution.samples_executed;
        let mut per = BTreeMap::new();
        let mut observational = BTreeSet::new();
        let mut compliance = BTreeSet::new();
        let mut evidence = BTreeMap::new();
        for (name, row) in record.criteria {
            if row.trials != trials
                || row.successes > trials
                || row.undecided > trials - row.successes
            {
                return Err(format!("invalid trial counts for {name}"));
            }
            if row.procedure.as_deref() == Some("COMPLIANCE") {
                compliance.insert(name.clone());
            }
            match row.mode.as_str() {
                "observational" => {
                    observational.insert(name.clone());
                }
                "inferential" => (),
                _ => return Err(format!("unknown criterion mode for {name}")),
            }
            let mut fields = row.bounds;
            fields.remove("wilsonLowerBound");
            if !row.failure_distribution.is_empty() {
                fields.insert(
                    "failureDistribution".into(),
                    serde_yaml::to_value(&row.failure_distribution).map_err(|e| e.to_string())?,
                );
            }
            evidence.insert(name.clone(), fields);
            let distribution = failure_counts(row.failure_distribution)?;
            per.insert(
                name,
                CriterionStatistics {
                    success_rate: build_success_rate_block(row.successes, trials),
                    successes: row.successes,
                    failures: trials - row.successes - row.undecided,
                    undecided: row.undecided,
                    failure_distribution: (!distribution.is_empty()).then_some(distribution),
                    normative_judgement: row.normative_judgement,
                },
            );
        }
        let single =
            (per.len() == 1).then(|| per.values().next().expect("one criterion").successes);
        let (successes, latency_distribution) = decode_latency(record.latency, trials, single)?;
        let undecided = record.aggregate_undecided;
        if undecided > trials - successes {
            return Err("invalid aggregate undecided count".into());
        }
        let mut provenance = record.factors;
        let experiment_id = provenance.remove("experimentId");
        let expiration = record.expiration.map(|e| e.block(&record.generated_at));
        Ok(Self {
            source_path: None,
            confidence_level: record.confidence_level,
            schema_version: record.schema_version,
            service_contract_id: record.service_contract_id,
            service_name: record.service_name,
            inputs_identity: record.inputs_identity,
            inputs: record.inputs,
            observational,
            compliance,
            evidence,
            generated_at: record.generated_at,
            experiment_id,
            footprint: record.footprint,
            covariates: record.covariate_profile,
            judge_bindings: record.judge_bindings,
            decision_judge_identity: record.decision_judge_identity,
            execution: record.execution,
            requirements: RequirementsBlock {
                min_pass_rate: if trials == 0 {
                    0.0
                } else {
                    lower_bound(
                        successes,
                        trials,
                        ConfidenceLevel::new(record.confidence_level),
                    )
                },
            },
            statistics: StatisticsBlock {
                success_rate: build_success_rate_block(successes, trials),
                successes,
                failures: trials - successes - undecided,
                undecided,
                failure_distribution: None,
                latency_distribution,
                per_criterion: Some(per),
            },
            cost: record.cost,
            expiration,
            provenance,
            content_fingerprint: record.content_fingerprint,
        })
    }
}

fn decode_latency(
    latency: Option<Latency>,
    trials: u32,
    single_successes: Option<u32>,
) -> Result<(u32, Option<super::baseline::LatencyBlock>), String> {
    let mut successes = 0;
    let mut latency_distribution = None;
    if let Some(latency) = latency {
        if latency.basis != "passing-samples"
            || latency.total_samples != trials
            || latency.contributing_samples > trials
            || latency.contributing_samples == 0
            || latency.sorted_passing_latencies_ms.len() != latency.contributing_samples as usize
            || !latency.sorted_passing_latencies_ms.is_sorted()
        {
            return Err("invalid passing-sample latency population".into());
        }
        successes = latency.contributing_samples;
        if single_successes.is_some_and(|count| count != successes)
            || latency
                .sorted_passing_latencies_ms
                .iter()
                .any(|ms| !ms.is_finite() || *ms < 0.0)
        {
            return Err("latency values disagree with the passing sample population".into());
        }
        latency_distribution =
            super::baseline::LatencyBlock::from_sorted(latency.sorted_passing_latencies_ms);
    } else if let Some(count) = single_successes {
        successes = count;
    }
    Ok((successes, latency_distribution))
}

impl Record {
    fn validate_header(&self) -> Result<(), String> {
        if !(self.confidence_level > 0.0 && self.confidence_level < 1.0) {
            return Err("confidenceLevel must be in (0, 1)".into());
        }
        if !matches!(
            self.schema_version.as_str(),
            BaselineSpec::SCHEMA_VERSION | BaselineSpec::V2
        ) || (self.schema_version == BaselineSpec::V2) != self.judge_bindings.is_some()
            || self.service_name.is_empty()
            || self.inputs_identity.is_empty()
            || self.criteria.is_empty()
        {
            return Err(
                "expected a family baseline record with service, input identity and criteria"
                    .into(),
            );
        }
        Ok(())
    }
}
