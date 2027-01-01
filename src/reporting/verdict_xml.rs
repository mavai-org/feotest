//! Verdict XML serialisation (the verdict XML interchange format).
//!
//! Serialises a [`VerdictRecord`] to XML conforming to the
//! `http://mavai.org/verdict/1.0` schema, version 1.13 (Statistical
//! Companion 1.7.1): the record states the methodology version whose
//! decision rules produced it, each decision names its versioned rule — a
//! normative criterion under smoke intent the smoke rule, with the count it
//! requires and the lower-tail p-value of the observed count — a
//! zero-failures criterion states its observational mode and its counts
//! alone, never a rate or a threshold (§1.4.5), and `<statistics>`
//! describes an inferential criterion only, each dimension
//! states whether the run enforced it or made it advisory, the record's
//! verdict is the overall test verdict over the enforced dimensions, and a
//! configuration refused before any sample ran carries its configuration
//! errors in place of a verdict. A criterion states the trials a judge left
//! undecided and what each of its judges did; the cost has a token row per
//! caller and model; a budget's exhaustion states whose budget it was and
//! how it was answered; and a run stopped because a judge could not be used
//! carries what was counted and no verdict. The output is a standalone
//! `<verdict-record>` document suitable for file-per-test persistence and
//! XSLT transformation to HTML.

use std::fmt::Write;
use std::io;
use std::path::Path;

use crate::latency::dimension::LatencyEvaluation;
use crate::latency::resolver::ThresholdProvenance;
use crate::model::TokenRow;
use crate::statistics::defaults::DEFAULT_CONFIDENCE;
use crate::statistics::rules::DecisionRule;
use crate::verdict::{JudgeActivity, RuleEvidence, StatisticalAnalysis, Verdict, VerdictRecord};

/// The XML namespace for the verdict interchange format.
const NAMESPACE: &str = "http://mavai.org/verdict/1.0";

/// The schema version this emitter writes.
const SCHEMA_VERSION: &str = "1.13";

/// Serialises verdict records to the verdict XML interchange format.
// mavai-ref: JVI-DQWKY4Z — do not remove (resolves in mavai-orchestrator)
pub struct VerdictXmlWriter;

impl VerdictXmlWriter {
    /// Serialises a single verdict record as a complete XML document.
    ///
    /// The `timestamp` parameter is an ISO 8601 string for the
    /// `timestamp` attribute on the root element. When `None`, the
    /// attribute is omitted.
    #[must_use]
    pub fn write_record(record: &VerdictRecord, timestamp: Option<&str>) -> String {
        let mut xml = String::with_capacity(4096);

        writeln!(xml, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>").unwrap();
        write!(xml, "<verdict-record xmlns=\"{NAMESPACE}\"").unwrap();
        let criteria = record.functional_assessment().criteria();
        let version = if criteria
            .iter()
            .flat_map(crate::verdict::CriterionRow::judges)
            .any(|judge| !judge.choice_checks.is_empty())
        {
            "1.15"
        } else if criteria
            .iter()
            .any(|r| r.origin().is_some() || r.contract_ref().is_some())
        {
            "1.14"
        } else {
            SCHEMA_VERSION
        };
        write!(xml, " version=\"{version}\"").unwrap();
        write!(
            xml,
            " methodology-version=\"{}\"",
            record.methodology_version()
        )
        .unwrap();
        if let Some(ts) = timestamp {
            write!(xml, " timestamp=\"{}\"", escape_attr(ts)).unwrap();
        }
        if let Some(id) = record.correlation_id() {
            write!(xml, " correlation-id=\"{}\"", escape_attr(id)).unwrap();
        }
        writeln!(xml, " generator=\"feotest/{}\">", env!("CARGO_PKG_VERSION")).unwrap();

        write_identity(&mut xml, record);
        write_execution(&mut xml, record);
        write_functional(&mut xml, record);
        write_latency(&mut xml, record);
        write_statistics(&mut xml, record);
        write_covariates(&mut xml, record);
        write_provenance(&mut xml, record);
        write_baseline(&mut xml, record);
        write_termination(&mut xml, record);
        write_cost(&mut xml, record);
        write_warnings(&mut xml, record);
        write_pacing(&mut xml, record);
        write_environment(&mut xml, record);
        write_per_criterion(&mut xml, record);
        write_standings(&mut xml, record);
        write_verdict(&mut xml, record);

        writeln!(xml, "</verdict-record>").unwrap();
        xml
    }

    /// Wraps multiple verdict XML fragments in a `<verdict-suite>` envelope.
    ///
    /// Each element of `record_xmls` should be a complete
    /// `<verdict-record>` document (including the XML declaration).
    /// The declaration is stripped before wrapping.
    #[must_use]
    pub fn wrap_suite(record_xmls: &[String], timestamp: Option<&str>) -> String {
        let mut xml =
            String::with_capacity(record_xmls.iter().map(String::len).sum::<usize>() + 256);

        writeln!(xml, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>").unwrap();
        write!(xml, "<verdict-suite xmlns=\"{NAMESPACE}\"").unwrap();
        if let Some(ts) = timestamp {
            write!(xml, " timestamp=\"{}\"", escape_attr(ts)).unwrap();
        }
        writeln!(xml, ">").unwrap();

        for record_xml in record_xmls {
            // Strip the XML declaration from each record before embedding.
            let content = record_xml
                .strip_prefix("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n")
                .unwrap_or(record_xml);
            writeln!(xml, "{content}").unwrap();
        }

        writeln!(xml, "</verdict-suite>").unwrap();
        xml
    }

    /// Writes a verdict record to a file.
    ///
    /// Creates parent directories if they do not exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be created or written.
    pub fn write_to_file(
        path: &Path,
        record: &VerdictRecord,
        timestamp: Option<&str>,
    ) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let xml = Self::write_record(record, timestamp);
        std::fs::write(path, xml)
    }
}

// ---------------------------------------------------------------------------
// Element writers
// ---------------------------------------------------------------------------

fn write_identity(w: &mut String, record: &VerdictRecord) {
    let id = record.identity();
    write!(
        w,
        "  <identity use-case-id=\"{}\"",
        escape_attr(id.service_contract_id())
    )
    .unwrap();
    if let Some(name) = id.test_name() {
        write!(w, " test-name=\"{}\"", escape_attr(name)).unwrap();
    }
    writeln!(w, "/>").unwrap();
}

fn write_execution(w: &mut String, record: &VerdictRecord) {
    let exec = record.execution();
    write!(w, "  <execution").unwrap();
    write!(w, " planned-samples=\"{}\"", exec.samples_planned()).unwrap();
    write!(w, " samples-executed=\"{}\"", exec.samples_executed()).unwrap();
    write!(w, " successes=\"{}\"", exec.successes()).unwrap();
    write!(w, " failures=\"{}\"", exec.failures()).unwrap();
    write!(
        w,
        " elapsed-ms=\"{}\"",
        exec.cost().total_time().as_millis()
    )
    .unwrap();
    write!(w, " intent=\"{}\"", record.intent()).unwrap();
    // The schema requires the test's confidence; a record built without one
    // (a hand-assembled record in a consumer's own tests) states the first
    // criterion's, else the framework default every test starts from.
    let confidence = record
        .confidence_level()
        .or_else(|| {
            record
                .statistical_analysis()
                .map(StatisticalAnalysis::confidence_level)
        })
        .unwrap_or(DEFAULT_CONFIDENCE);
    write!(w, " confidence=\"{confidence}\"").unwrap();
    writeln!(w, "/>").unwrap();
}

fn write_functional(w: &mut String, record: &VerdictRecord) {
    // A run without a verdict has no functional result to summarise.
    let Some(func) = record
        .functional_summary()
        .filter(|_| record.verdict().is_some())
    else {
        return;
    };
    let has_distribution = !func.failure_distribution().is_empty();

    write!(w, "  <functional").unwrap();
    write!(w, " successes=\"{}\"", func.pass()).unwrap();
    write!(w, " failures=\"{}\"", func.fail()).unwrap();
    write!(w, " pass-rate=\"{:.4}\"", func.pass_rate()).unwrap();

    if has_distribution {
        writeln!(w, ">").unwrap();
        writeln!(w, "    <failure-distribution>").unwrap();
        for (name, count) in func.failure_distribution() {
            writeln!(
                w,
                "      <check name=\"{}\" count=\"{count}\"/>",
                escape_attr(name)
            )
            .unwrap();
        }
        writeln!(w, "    </failure-distribution>").unwrap();
        writeln!(w, "  </functional>").unwrap();
    } else {
        writeln!(w, "/>").unwrap();
    }
}

fn write_latency(w: &mut String, record: &VerdictRecord) {
    let Some(latency) = record.latency() else {
        return;
    };

    write!(w, "  <latency").unwrap();
    write!(
        w,
        " successful-samples=\"{}\"",
        latency.successful_samples()
    )
    .unwrap();
    // The mode is stated exactly when the verdict is.
    if let Some(verdict) = latency.verdict() {
        write!(w, " verdict=\"{}\"", verdict_str(verdict)).unwrap();
        write!(w, " mode=\"{}\"", latency.mode().name()).unwrap();
    }
    writeln!(w, ">").unwrap();

    if !latency.observed_percentiles().is_empty() {
        writeln!(w, "    <observed>").unwrap();
        for (percentile, duration) in latency.observed_percentiles() {
            writeln!(
                w,
                "      <percentile label=\"{}\" value-ms=\"{}\"/>",
                percentile.label(),
                duration.as_millis()
            )
            .unwrap();
        }
        writeln!(w, "    </observed>").unwrap();
    }

    if !latency.evaluations().is_empty() {
        writeln!(w, "    <evaluations>").unwrap();
        for evaluation in latency.evaluations() {
            write_evaluation(w, evaluation);
        }
        writeln!(w, "    </evaluations>").unwrap();
    }

    writeln!(w, "  </latency>").unwrap();
}

/// One `<evaluation>`: every evaluation names the rule that decided it and
/// that rule's outcome as its status, whatever the dimension's mode; a
/// saturated baseline-derived evaluation carries no threshold and no
/// baseline rank, and an explicit requirement its within-threshold and
/// required counts.
fn write_evaluation(w: &mut String, evaluation: &LatencyEvaluation) {
    write!(
        w,
        "      <evaluation percentile=\"{}\"",
        evaluation.percentile().label()
    )
    .unwrap();
    if let Some(observed) = evaluation.observed() {
        write!(w, " observed-ms=\"{}\"", observed.as_millis()).unwrap();
    }
    if let Some(threshold) = evaluation.threshold() {
        write!(w, " threshold-ms=\"{}\"", threshold.as_millis()).unwrap();
    }
    match evaluation.provenance() {
        ThresholdProvenance::Explicit => {
            write!(w, " provenance=\"explicit\"").unwrap();
        }
        ThresholdProvenance::BaselineDerived {
            confidence,
            rank,
            n,
        } => {
            write!(w, " provenance=\"baseline-derived\"").unwrap();
            write!(w, " baseline-confidence=\"{confidence}\"").unwrap();
            if let Some(rank) = rank {
                write!(w, " baseline-rank=\"{rank}\"").unwrap();
            }
            write!(w, " baseline-n=\"{n}\"").unwrap();
        }
    }
    write!(w, " status=\"{}\"", evaluation.status().name()).unwrap();
    write_rule(w, evaluation.decision_rule());
    if let Some(within) = evaluation.within_threshold() {
        write!(w, " within-threshold=\"{within}\"").unwrap();
    }
    if let Some(required) = evaluation.required_within() {
        write!(w, " required-within=\"{required}\"").unwrap();
    }
    writeln!(w, "/>").unwrap();
}

/// The `decision-rule` and `decision-rule-version` attributes.
fn write_rule(w: &mut String, rule: DecisionRule) {
    write!(
        w,
        " decision-rule=\"{}\" decision-rule-version=\"{}\"",
        rule.id(),
        rule.version()
    )
    .unwrap();
}

/// The statistics of the first criterion a rule decided. With trials left
/// undecided that criterion was decided by two counts and no one of them is
/// its statistics, so none are stated.
fn write_statistics(w: &mut String, record: &VerdictRecord) {
    let Some(stats) = record.statistical_analysis() else {
        return;
    };
    if record
        .functional_summary()
        .is_some_and(|row| row.undecided() > 0)
    {
        return;
    }

    write!(w, "  <statistics").unwrap();
    write!(w, " confidence-level=\"{:.4}\"", stats.confidence_level()).unwrap();
    write!(w, " standard-error=\"{:.4}\"", stats.standard_error()).unwrap();
    write!(w, " wilson-lower=\"{:.4}\"", stats.wilson_lower()).unwrap();
    write!(w, " threshold=\"{:.4}\"", stats.threshold()).unwrap();
    write!(w, " threshold-origin=\"{}\"", stats.threshold_origin()).unwrap();
    if let Some(p_value) = stats.evidence().p_value() {
        write!(w, " p-value=\"{p_value}\"").unwrap();
    }
    if let RuleEvidence::Regression(evidence) = stats.evidence() {
        let optional = [
            (
                "size-at-assumed-common-rate",
                evidence.size_at_assumed_common_rate,
            ),
            ("design-alternative-rate", evidence.design_alternative_rate),
            ("design-power", evidence.design_power),
            ("resolved-test-power", evidence.resolved_test_power),
        ];
        for (name, value) in optional {
            if let Some(value) = value {
                write!(w, " {name}=\"{value}\"").unwrap();
            }
        }
    }
    writeln!(w, "/>").unwrap();
}

fn write_covariates(w: &mut String, record: &VerdictRecord) {
    let cov = record.covariate_status();

    if cov.aligned() && cov.misalignments().is_empty() {
        writeln!(w, "  <covariates aligned=\"true\"/>").unwrap();
        return;
    }

    writeln!(
        w,
        "  <covariates aligned=\"{}\">",
        if cov.aligned() { "true" } else { "false" }
    )
    .unwrap();
    for m in cov.misalignments() {
        writeln!(
            w,
            "    <misalignment key=\"{}\" baseline-value=\"{}\" observed-value=\"{}\"/>",
            escape_attr(m.key()),
            escape_attr(m.baseline_value()),
            escape_attr(m.observed_value())
        )
        .unwrap();
    }
    writeln!(w, "  </covariates>").unwrap();
}

fn write_provenance(w: &mut String, record: &VerdictRecord) {
    let Some(prov) = record.spec_provenance() else {
        return;
    };

    write!(w, "  <provenance origin=\"{}\"", prov.threshold_origin()).unwrap();
    if let Some(file) = prov.spec_filename() {
        write!(w, " spec-filename=\"{}\"", escape_attr(file)).unwrap();
    }
    if let Some(cref) = prov.contract_ref() {
        write!(w, " contract-ref=\"{}\"", escape_attr(cref)).unwrap();
    }

    if let Some(exp) = prov.expiration() {
        writeln!(w, ">").unwrap();
        write!(w, "    <expiration status=\"{}\"", exp.status().xml_name()).unwrap();
        if let Some(at) = exp.expires_at() {
            write!(w, " expires-at=\"{}\"", escape_attr(at)).unwrap();
        }
        write!(
            w,
            " requires-warning=\"{}\"",
            exp.status().requires_warning()
        )
        .unwrap();
        writeln!(w, "/>").unwrap();
        writeln!(w, "  </provenance>").unwrap();
    } else {
        writeln!(w, "/>").unwrap();
    }
}

fn write_baseline(w: &mut String, record: &VerdictRecord) {
    let Some(bp) = record.baseline_provenance() else {
        return;
    };

    write!(w, "  <baseline").unwrap();
    write!(w, " source-file=\"{}\"", escape_attr(bp.source_file())).unwrap();
    write!(w, " generated-at=\"{}\"", escape_attr(bp.generated_at())).unwrap();
    write!(w, " samples=\"{}\"", bp.baseline_samples()).unwrap();
    write!(w, " baseline-rate=\"{:.4}\"", bp.baseline_rate()).unwrap();
    write!(w, " derived-threshold=\"{:.4}\"", bp.derived_threshold()).unwrap();
    writeln!(w, "/>").unwrap();
}

fn write_termination(w: &mut String, record: &VerdictRecord) {
    let term = record.execution().termination();
    write!(w, "  <termination reason=\"{}\"", term.reason()).unwrap();
    if let Some(behaviour) = term.on_exhausted() {
        write!(w, " on-exhausted=\"{behaviour}\"").unwrap();
    }
    if let Some(owner) = term.budget_owner() {
        write!(w, " budget-owner=\"{}\"", escape_attr(owner)).unwrap();
    }
    if let Some(detail) = term.detail() {
        write!(w, " detail=\"{}\"", escape_attr(detail)).unwrap();
    }
    writeln!(w, "/>").unwrap();
}

fn write_cost(w: &mut String, record: &VerdictRecord) {
    let cost = record.execution().cost();
    write!(w, "  <cost").unwrap();
    write!(w, " total-time-ms=\"{}\"", cost.total_time().as_millis()).unwrap();
    write!(w, " total-tokens=\"{}\"", cost.total_tokens()).unwrap();
    write!(
        w,
        " avg-time-per-sample-ms=\"{}\"",
        cost.avg_time_per_sample().as_millis()
    )
    .unwrap();
    write!(
        w,
        " avg-tokens-per-sample=\"{}\"",
        cost.avg_tokens_per_sample()
    )
    .unwrap();
    if cost.tokens().is_empty() {
        writeln!(w, "/>").unwrap();
        return;
    }
    writeln!(w, ">").unwrap();
    for row in cost.tokens() {
        write_token_row(w, row);
    }
    writeln!(w, "  </cost>").unwrap();
}

/// One `<tokens>` row: what one caller spent on one model.
fn write_token_row(w: &mut String, row: &TokenRow) {
    write!(
        w,
        "    <tokens caller=\"{}\" kind=\"{}\"",
        escape_attr(&row.caller),
        row.kind.name()
    )
    .unwrap();
    if let Some(provider) = &row.provider {
        write!(w, " provider=\"{}\"", escape_attr(provider)).unwrap();
    }
    write!(w, " model=\"{}\"", escape_attr(&row.model)).unwrap();
    for (name, count) in [
        ("input", row.input),
        ("output", row.output),
        ("unsplit", row.unsplit),
    ] {
        if let Some(count) = count {
            write!(w, " {name}=\"{count}\"").unwrap();
        }
    }
    writeln!(w, "/>").unwrap();
}

fn write_warnings(w: &mut String, record: &VerdictRecord) {
    if record.warnings().is_empty() {
        return;
    }

    writeln!(w, "  <warnings>").unwrap();
    for warning in record.warnings() {
        writeln!(
            w,
            "    <warning code=\"{}\">{}</warning>",
            escape_attr(warning.code()),
            escape_text(warning.message())
        )
        .unwrap();
    }
    writeln!(w, "  </warnings>").unwrap();
}

fn write_pacing(w: &mut String, record: &VerdictRecord) {
    let Some(pacing) = record.pacing() else {
        return;
    };
    write!(w, "  <pacing").unwrap();
    write!(w, " max-rps=\"{}\"", pacing.max_rps()).unwrap();
    write!(w, " max-rpm=\"{}\"", pacing.max_rpm()).unwrap();
    write!(w, " max-concurrent=\"{}\"", pacing.max_concurrent()).unwrap();
    write!(
        w,
        " effective-min-delay-ms=\"{}\"",
        pacing.effective_min_delay_ms()
    )
    .unwrap();
    write!(
        w,
        " effective-concurrency=\"{}\"",
        pacing.effective_concurrency()
    )
    .unwrap();
    write!(w, " effective-rps=\"{}\"", pacing.effective_rps()).unwrap();
    writeln!(w, "/>").unwrap();
}

fn write_environment(w: &mut String, record: &VerdictRecord) {
    if record.environment().is_empty() {
        return;
    }
    writeln!(w, "  <environment>").unwrap();
    for (key, value) in record.environment() {
        writeln!(
            w,
            "    <entry key=\"{}\" value=\"{}\"/>",
            escape_attr(key),
            escape_attr(value)
        )
        .unwrap();
    }
    writeln!(w, "  </environment>").unwrap();
}

/// The verdict's wire form for the verdict XML `VerdictEnum`.
const fn verdict_str(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Pass => "PASS",
        Verdict::Fail => "FAIL",
        Verdict::Inconclusive => "INCONCLUSIVE",
    }
}

/// Emits the `<per-criterion>` bundle: one `<criterion>` row per criterion
/// plus the `<composite>` verdict over them, with the functional
/// dimension's mode. Present whenever the run
/// evaluated criteria (the normal case for a contract-driven run), which is
/// absent for a refused configuration, which judged nothing.
fn write_standings(w: &mut String, record: &VerdictRecord) {
    let mut criteria = record
        .functional_assessment()
        .criteria()
        .iter()
        .filter_map(|criterion| Some((criterion.name(), criterion.standings.as_ref()?)))
        .peekable();
    if criteria.peek().is_none() {
        return;
    }
    w.push_str("  <postcondition-standings>\n");
    for (name, standings) in criteria {
        write!(w, "    <criterion name=\"{}\"", escape_attr(name)).unwrap();
        if let Some(slack) = &standings.optional_slack {
            write!(w, " optional-slack=\"{}\"", escape_attr(slack)).unwrap();
        }
        w.push_str(">\n");
        for row in &standings.rows {
            let counts = &row.counts;
            write!(w, "      <row input-index=\"{}\" check=\"{}\" optional=\"{}\" passed=\"{}\" failed=\"{}\" skipped=\"{}\" observed-fraction=\"{}\"", row.input_index, escape_attr(&row.check), row.optional, counts.passed, counts.failed, counts.skipped, row.observed_fraction).unwrap();
            if row.input_origin {
                w.push_str(" provenance=\"input\"");
            }
            if counts.cannot_judge > 0 {
                write!(w, " cannot-judge=\"{}\"", counts.cannot_judge).unwrap();
            }
            if counts.judge_undelivered > 0 {
                write!(w, " judge-undelivered=\"{}\"", counts.judge_undelivered).unwrap();
            }
            for (key, value) in [
                ("form", &row.form),
                ("path", &row.path),
                ("expected", &row.expected),
            ] {
                if let Some(value) = value {
                    write!(w, " {key}=\"{}\"", escape_attr(value)).unwrap();
                }
            }
            if row.elided > 0 {
                write!(w, " elided=\"{}\"", row.elided).unwrap();
            }
            if row.observed.is_empty() {
                w.push_str("/>\n");
            } else {
                w.push_str(">\n");
                for item in &row.observed {
                    writeln!(
                        w,
                        "        <observed excerpt=\"{}\" count=\"{}\" held=\"{}\"/>",
                        escape_attr(&item.excerpt),
                        item.count,
                        item.held
                    )
                    .unwrap();
                }
                w.push_str("      </row>\n");
            }
        }
        w.push_str("    </criterion>\n");
    }
    w.push_str("  </postcondition-standings>\n");
}

fn write_per_criterion(w: &mut String, record: &VerdictRecord) {
    let assessment = record.functional_assessment();
    if assessment.criteria().is_empty() {
        return;
    }

    writeln!(w, "  <per-criterion>").unwrap();
    for row in assessment.criteria() {
        write!(w, "    <criterion").unwrap();
        write!(w, " id=\"{}\"", escape_attr(row.name())).unwrap();
        write!(w, " verdict=\"{}\"", verdict_str(row.verdict())).unwrap();
        if let Some(origin) = row.origin() {
            write!(w, " origin=\"{origin}\"").unwrap();
        }
        if let Some(reference) = row.contract_ref() {
            write!(w, " contract-ref=\"{}\"", escape_attr(reference)).unwrap();
        }
        // The mode is stated only when observational; absent, the row is
        // inferential.
        if row.mode().is_observational() {
            write!(w, " mode=\"{}\"", row.mode().name()).unwrap();
        }
        write!(w, " pass=\"{}\"", row.pass()).unwrap();
        write!(w, " fail=\"{}\"", row.fail()).unwrap();
        if row.undecided() > 0 {
            write!(w, " undecided=\"{}\"", row.undecided()).unwrap();
        }
        if let Some(cause) = row.cause() {
            write!(w, " cause=\"{cause}\"").unwrap();
        }
        // The per-trial outcome is two-valued; inconclusive is a
        // verdict-level state, never a per-sample tally.
        write!(w, " inconclusive=\"0\"").unwrap();
        write!(w, " total=\"{}\"", row.total()).unwrap();
        // observed-rate is undefined for a zero-trial criterion, and an
        // observational criterion estimates no rate (§1.4.5): its row states
        // the counts alone. It carries no analysis, hence no threshold, rule
        // or required count either. With undecided trials the rate lies
        // between two values, so none is stated.
        if row.total() > 0 && row.undecided() == 0 && !row.mode().is_observational() {
            write!(w, " observed-rate=\"{:.4}\"", row.pass_rate()).unwrap();
        }
        if let Some(analysis) = row.statistical_analysis() {
            write!(w, " threshold=\"{:.4}\"", analysis.threshold()).unwrap();
            write_rule(w, analysis.decision_rule());
            // The count the rule decided with; absent when no count can pass.
            if let Some(required) = analysis.required_pass() {
                write!(w, " required-pass=\"{required}\"").unwrap();
            }
        }
        if row.judges().is_empty() {
            writeln!(w, "/>").unwrap();
        } else {
            writeln!(w, ">").unwrap();
            for judge in row.judges() {
                write_judge(w, judge);
            }
            writeln!(w, "    </criterion>").unwrap();
        }
    }
    writeln!(
        w,
        "    <composite value=\"{}\" mode=\"{}\"/>",
        verdict_str(assessment.composite()),
        assessment.mode().name()
    )
    .unwrap();
    writeln!(w, "  </per-criterion>").unwrap();
}

/// One `<judge>`: what a judge the criterion names did, the first requests
/// that brought no judgement, and its reasoning on the first trials it
/// failed, each with the count it leaves out.
fn write_judge(w: &mut String, judge: &JudgeActivity) {
    write!(
        w,
        "      <judge name=\"{}\" fingerprint=\"{}\"",
        escape_attr(judge.name()),
        escape_attr(judge.fingerprint())
    )
    .unwrap();
    write!(w, " passed=\"{}\"", judge.passed()).unwrap();
    write!(w, " failed=\"{}\"", judge.failed()).unwrap();
    write!(w, " cannot-judge=\"{}\"", judge.cannot_judge()).unwrap();
    write!(w, " undelivered=\"{}\"", judge.undelivered()).unwrap();
    write!(w, " skipped=\"{}\"", judge.skipped()).unwrap();
    if let Some(retries) = judge.retries() {
        write!(w, " retries=\"{retries}\"").unwrap();
    }
    for (name, count) in [
        ("errors-elided", judge.errors_elided()),
        ("failed-elided", judge.failed_elided()),
    ] {
        if count > 0 {
            write!(w, " {name}=\"{count}\"").unwrap();
        }
    }
    if judge.undelivered_by_cause().is_empty()
        && judge.errors().is_empty()
        && judge.failed_trials().is_empty()
        && judge.choice_checks.is_empty()
    {
        writeln!(w, "/>").unwrap();
        return;
    }
    writeln!(w, ">").unwrap();
    for (cause, count) in judge.undelivered_by_cause() {
        writeln!(
            w,
            "        <undelivered cause=\"{}\" count=\"{count}\"/>",
            escape_attr(cause)
        )
        .unwrap();
    }
    for error in judge.errors() {
        write!(w, "        <error trial=\"{}\"", error.trial).unwrap();
        if let Some(status) = error.status {
            write!(w, " status=\"{status}\"").unwrap();
        }
        writeln!(w, " message=\"{}\"/>", escape_attr(&error.message)).unwrap();
    }
    for failed in judge.failed_trials() {
        writeln!(
            w,
            "        <failed-trial trial=\"{}\" input-index=\"{}\">",
            failed.trial, failed.input_index
        )
        .unwrap();
        writeln!(
            w,
            "          <reasoning>{}</reasoning>",
            escape_text(&failed.reasoning)
        )
        .unwrap();
        writeln!(w, "        </failed-trial>").unwrap();
    }
    write_choice_checks(w, judge);
    writeln!(w, "      </judge>").unwrap();
}

fn write_choice_checks(w: &mut String, judge: &JudgeActivity) {
    for check in &judge.choice_checks {
        writeln!(
            w,
            r#"        <choice-check check-index="{}" total="{}">"#,
            check.check_index, check.total
        )
        .unwrap();
        for (cause, count) in &check.counts {
            writeln!(
                w,
                r#"          <count cause="{}" trials="{count}"/>"#,
                escape_attr(cause)
            )
            .unwrap();
        }
        for example in &check.examples {
            writeln!(
                w,
                r#"          <example trial="{}" input-index="{}">"#,
                example.trial, example.input_index
            )
            .unwrap();
            let evidence = &example.evidence;
            if let (Some(label), Some(probability)) = (&evidence.label, &evidence.probability) {
                writeln!(
                    w,
                    r#"            <selected label="{}" probability="{}"/>"#,
                    escape_attr(label),
                    escape_attr(probability)
                )
                .unwrap();
            } else {
                writeln!(
                    w,
                    "            <undecided>{}</undecided>",
                    escape_text(&evidence.cause)
                )
                .unwrap();
            }
            writeln!(w, "          </example>").unwrap();
        }
        writeln!(w, "        </choice-check>").unwrap();
    }
}

/// The `<verdict>`: the overall test verdict over the enforced dimensions
/// and — when one rule decided every enforced dimension — that rule; for a
/// refused configuration, the ordered configuration-error list and no
/// value; for a run stopped on a judge's defect, the reason alone.
fn write_verdict(w: &mut String, record: &VerdictRecord) {
    write!(w, "  <verdict").unwrap();
    if let Some(verdict) = record.verdict() {
        write!(w, " value=\"{}\"", verdict_str(verdict)).unwrap();
        if let Some(rule) = record.single_decision_rule() {
            write_rule(w, rule);
        }
    } else if record.is_refused() {
        let codes: Vec<&str> = record
            .configuration_errors()
            .iter()
            .map(|e| e.code())
            .collect();
        write!(w, " configuration-error=\"{}\"", codes.join(" ")).unwrap();
    }
    let reason = record.verdict_reason();
    if !reason.is_empty() {
        write!(w, " reason=\"{}\"", escape_attr(reason)).unwrap();
    }
    writeln!(w, "/>").unwrap();
}

// ---------------------------------------------------------------------------
// XML escaping
// ---------------------------------------------------------------------------

/// The text with every character XML 1.0 cannot carry replaced by U+FFFD: a
/// model's reasoning and a provider's error body are written by others, and
/// one control character would make the whole document unreadable.
pub(super) fn xml_text(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\t' | '\n' | '\r' => c,
            '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => char::REPLACEMENT_CHARACTER,
            _ => c,
        })
        .collect()
}

/// Escapes special characters for use in XML attribute values.
fn escape_attr(text: &str) -> String {
    xml_text(text)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Escapes special characters for use in XML text content.
fn escape_text(text: &str) -> String {
    xml_text(text)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::PacingConfig;
    use crate::latency::dimension::{EvaluationStatus, LatencyDimension, LatencyEvaluation};
    use crate::latency::percentile::Percentile;
    use crate::latency::resolver::ThresholdProvenance;
    use crate::model::{
        CostSummary, ExecutionSummary, ExpirationInfo, ExpirationStatus, PacingSummary,
        TerminationInfo, TerminationReason, TestIdentity, TestIntent, ThresholdOrigin, Warning,
    };
    use crate::oracle_examples::{analysis_of, regression_row, two_criteria};
    use crate::statistics::rules::{ConfigurationError, EnforcementMode};
    use crate::verdict::{
        BaselineProvenance, CovariateStatus, CriterionRow, FunctionalAssessment, Misalignment,
        SpecProvenance,
    };
    use insta::assert_snapshot;
    use std::time::Duration;

    fn sample_execution(
        planned: u32,
        executed: u32,
        successes: u32,
        failures: u32,
    ) -> ExecutionSummary {
        ExecutionSummary::new(
            planned,
            executed,
            successes,
            failures,
            TerminationInfo::new(TerminationReason::Completed),
            CostSummary::new(Duration::from_millis(500), 1000, executed),
        )
    }

    /// Oracle case `worked_example_pass_above_cutoff`: 97 of 100 against a
    /// baseline of 951 of 1000, cutoff 91.
    fn pass_record() -> VerdictRecord {
        let row = regression_row("worked_example_pass_above_cutoff", "result");
        let analysis = analysis_of(&row);
        let provenance =
            SpecProvenance::new(ThresholdOrigin::Empirical).with_spec_filename("my-service.yaml");
        let baseline_prov = BaselineProvenance::new(
            "my-service.yaml",
            "2026-03-27T10:00:00Z",
            1000,
            0.951,
            analysis.threshold(),
        );

        VerdictRecord::builder(
            TestIdentity::new("my-service").with_test_name("test_translation"),
            Verdict::Pass,
            TestIntent::Verification,
            sample_execution(100, 100, row.pass(), row.fail()),
            FunctionalAssessment::single(row),
        )
        .confidence_level(0.95)
        .statistical_analysis(analysis)
        .spec_provenance(provenance)
        .baseline_provenance(baseline_prov)
        .build()
    }

    /// Oracle case `worked_example_fail_deep_degradation`: 80 of 100 against
    /// a baseline of 951 of 1000, cutoff 91.
    fn fail_record() -> VerdictRecord {
        let row = regression_row("worked_example_fail_deep_degradation", "result");
        let analysis = analysis_of(&row);

        VerdictRecord::builder(
            TestIdentity::new("my-service").with_test_name("test_accuracy"),
            Verdict::Fail,
            TestIntent::Verification,
            sample_execution(100, 100, row.pass(), row.fail()),
            FunctionalAssessment::single(row),
        )
        .confidence_level(0.95)
        .statistical_analysis(analysis)
        .build()
    }

    /// A requirement and a baseline over the same postconditions as two
    /// criteria: oracle case `two_criteria_fail_regression` (925 of 1000;
    /// the requirement of 0.90 at alpha 0.01 is demonstrated, the Fisher
    /// cutoff of 933 against 951 of 1000 is not reached).
    fn two_criteria_record() -> VerdictRecord {
        let (rows, triggering) = two_criteria("two_criteria_fail_regression");
        VerdictRecord::builder(
            TestIdentity::new("offer-extraction"),
            Verdict::Fail,
            TestIntent::Verification,
            sample_execution(1000, 1000, 925, 75),
            FunctionalAssessment::new(rows),
        )
        .triggering(triggering)
        .confidence_level(0.95)
        .build()
    }

    /// A zero-failures criterion over `pass + fail` trials: observational,
    /// decided by no rule, so the record carries no statistics and
    /// discloses its sample count alone.
    fn zero_failures_record(pass: u32, fail: u32) -> VerdictRecord {
        let verdict = if fail == 0 {
            Verdict::Pass
        } else {
            Verdict::Fail
        };
        let distribution = if fail == 0 {
            vec![]
        } else {
            vec![("no-harmful-advice".to_owned(), fail)]
        };
        let row = CriterionRow::new(
            "harmful-advice-is-rejected",
            pass,
            fail,
            distribution,
            None,
            verdict,
        )
        .observational();
        let total = pass + fail;
        VerdictRecord::builder(
            TestIdentity::new("harmful-advice-is-rejected"),
            verdict,
            TestIntent::Verification,
            sample_execution(total, total, pass, fail),
            FunctionalAssessment::single(row),
        )
        .confidence_level(0.95)
        .spec_provenance(SpecProvenance::new(ThresholdOrigin::Policy))
        .environment(vec![(
            "sizing-declared-samples".to_owned(),
            total.to_string(),
        )])
        .build()
    }

    /// A zero-failures criterion declared before an inferential one: the
    /// statistics describe the inferential criterion (oracle case
    /// `worked_example_pass_above_cutoff`, 97 of 100), never the
    /// observational one.
    fn mixed_record() -> VerdictRecord {
        let observational =
            CriterionRow::new("no-harmful-advice", 100, 0, vec![], None, Verdict::Pass)
                .observational();
        let inferential = regression_row("worked_example_pass_above_cutoff", "well-formed");
        let analysis = analysis_of(&inferential);
        VerdictRecord::builder(
            TestIdentity::new("consult-advice"),
            Verdict::Pass,
            TestIntent::Verification,
            sample_execution(100, 100, inferential.pass(), inferential.fail()),
            FunctionalAssessment::new(vec![observational, inferential]),
        )
        .confidence_level(0.95)
        .statistical_analysis(analysis)
        .spec_provenance(SpecProvenance::new(ThresholdOrigin::Empirical))
        .build()
    }

    fn refused_record() -> VerdictRecord {
        VerdictRecord::refused(
            TestIdentity::new("offer-extraction"),
            TestIntent::Verification,
            ExecutionSummary::new(
                200,
                0,
                0,
                0,
                TerminationInfo::new(TerminationReason::ConfigurationRefused)
                    .with_detail("the test (200 samples) is larger than its baseline (100 trials)"),
                CostSummary::new(Duration::ZERO, 0, 0),
            ),
            vec![
                ConfigurationError::ComplianceInfeasible,
                ConfigurationError::TestLargerThanBaseline,
            ],
        )
        .confidence_level(0.95)
        .build()
    }

    fn inconclusive_covariate_record() -> VerdictRecord {
        let cov = CovariateStatus::new(
            false,
            vec![Misalignment::new("model", "gpt-4o", "gpt-4o-mini")],
            vec![
                ("model".to_string(), "gpt-4o".to_string()),
                ("region".to_string(), "us-east-1".to_string()),
            ],
            vec![
                ("model".to_string(), "gpt-4o-mini".to_string()),
                ("region".to_string(), "us-east-1".to_string()),
            ],
        );

        VerdictRecord::builder(
            TestIdentity::new("covariate-test"),
            Verdict::Inconclusive,
            TestIntent::Verification,
            sample_execution(100, 100, 85, 15),
            FunctionalAssessment::single(CriterionRow::result(
                85,
                15,
                vec![],
                Verdict::Inconclusive,
            )),
        )
        .covariate_status(cov)
        .build()
    }

    fn record_with_latency() -> VerdictRecord {
        let row = regression_row("worked_example_pass_above_cutoff", "result");
        let analysis = analysis_of(&row);

        let latency = LatencyDimension::from_parts(
            vec![
                LatencyEvaluation::new(
                    Percentile::P50,
                    Some(Duration::from_millis(120)),
                    Some(Duration::from_millis(200)),
                    ThresholdProvenance::Explicit,
                    EvaluationStatus::Pass,
                ),
                LatencyEvaluation::new(
                    Percentile::P95,
                    Some(Duration::from_millis(450)),
                    None,
                    ThresholdProvenance::BaselineDerived {
                        confidence: 0.95,
                        rank: None,
                        n: 95,
                    },
                    EvaluationStatus::Saturated,
                ),
                LatencyEvaluation::new(
                    Percentile::P99,
                    Some(Duration::from_millis(780)),
                    Some(Duration::from_millis(800)),
                    ThresholdProvenance::BaselineDerived {
                        confidence: 0.95,
                        rank: Some(94),
                        n: 95,
                    },
                    EvaluationStatus::Pass,
                ),
            ],
            97,
        );

        VerdictRecord::builder(
            TestIdentity::new("latency-service").with_test_name("test_response_time"),
            Verdict::Inconclusive,
            TestIntent::Verification,
            sample_execution(100, 100, row.pass(), row.fail()),
            FunctionalAssessment::single(row),
        )
        .confidence_level(0.95)
        .statistical_analysis(analysis)
        .latency(latency)
        .build()
    }

    /// The latency dimension advisory, after the companion's worked
    /// example: the functional criterion passes, the explicit p90 ≤ 600 ms
    /// requirement FAILs by its rule and is reported, and the test passes.
    fn record_with_advisory_latency() -> VerdictRecord {
        let row = regression_row("worked_example_pass_above_cutoff", "result");
        let analysis = analysis_of(&row);
        let latency = LatencyDimension::from_parts(
            vec![LatencyEvaluation::new(
                Percentile::P90,
                Some(Duration::from_millis(690)),
                Some(Duration::from_millis(600)),
                ThresholdProvenance::Explicit,
                EvaluationStatus::Fail,
            )],
            93,
        )
        .with_mode(EnforcementMode::Advisory);
        VerdictRecord::builder(
            TestIdentity::new("latency-service").with_test_name("test_response_time"),
            Verdict::Pass,
            TestIntent::Verification,
            sample_execution(100, 100, row.pass(), row.fail()),
            FunctionalAssessment::single(row),
        )
        .confidence_level(0.95)
        .statistical_analysis(analysis)
        .latency(latency)
        .build()
    }

    fn record_with_warnings() -> VerdictRecord {
        VerdictRecord::builder(
            TestIdentity::new("warned-service"),
            Verdict::Pass,
            TestIntent::Smoke,
            sample_execution(10, 10, 10, 0),
            FunctionalAssessment::single(CriterionRow::result(10, 0, vec![], Verdict::Pass)),
        )
        .warning(Warning::new(
            "UNDERSIZED",
            "result: this size cannot demonstrate compliance with 90% (N = 10, need at least \
             29). A PASS at this size is not evidence of compliance; the smoke result reports \
             only whether there is evidence of non-compliance.",
        ))
        .warning(Warning::new(
            "SMOKE_NORMATIVE",
            "result: FAIL not possible at this size; this result carries no evidence about \
             the service.",
        ))
        .build()
    }

    // -----------------------------------------------------------------------
    // Unit tests
    // -----------------------------------------------------------------------

    #[test]
    fn escape_attr_handles_special_characters() {
        assert_eq!(escape_attr("a & b"), "a &amp; b");
        assert_eq!(escape_attr("<script>"), "&lt;script&gt;");
        assert_eq!(escape_attr("he said \"hi\""), "he said &quot;hi&quot;");
        assert_eq!(escape_attr("it's"), "it&apos;s");
    }

    #[test]
    fn escape_text_handles_special_characters() {
        assert_eq!(escape_text("a & b"), "a &amp; b");
        assert_eq!(escape_text("<tag>"), "&lt;tag&gt;");
        // Quotes are not escaped in text content
        assert_eq!(escape_text("he said \"hi\""), "he said \"hi\"");
    }

    #[test]
    fn xml_starts_with_declaration() {
        let xml = VerdictXmlWriter::write_record(&pass_record(), Some("2026-04-01T12:00:00Z"));
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
    }

    #[test]
    fn xml_contains_namespace() {
        let xml = VerdictXmlWriter::write_record(&pass_record(), Some("2026-04-01T12:00:00Z"));
        assert!(xml.contains("xmlns=\"http://mavai.org/verdict/1.0\""));
    }

    #[test]
    fn xml_contains_generator() {
        let xml = VerdictXmlWriter::write_record(&pass_record(), Some("2026-04-01T12:00:00Z"));
        assert!(xml.contains("generator=\"feotest/"));
    }

    #[test]
    fn a_record_states_its_schema_version_and_its_methodology() {
        let xml = VerdictXmlWriter::write_record(&pass_record(), Some("2026-04-01T12:00:00Z"));
        assert!(xml.contains("version=\"1.13\""));
        assert!(xml.contains("methodology-version=\"1.7.1\""));
        assert!(xml.contains(
            "<criterion id=\"result\" verdict=\"PASS\" pass=\"97\" fail=\"3\" \
             inconclusive=\"0\" total=\"100\" observed-rate=\"0.9700\" threshold=\"0.9100\" \
             decision-rule=\"regression/fisher\" decision-rule-version=\"1\" \
             required-pass=\"91\"/>"
        ));
        assert!(xml.contains("<composite value=\"PASS\" mode=\"enforced\"/>"));
        // One rule decided the whole test, so <verdict> names it.
        assert!(xml.contains(
            "<verdict value=\"PASS\" decision-rule=\"regression/fisher\" \
             decision-rule-version=\"1\""
        ));
    }

    #[test]
    fn a_zero_failures_row_states_its_mode_and_counts_alone() {
        for (pass, fail) in [(300, 0), (2989, 11)] {
            let xml = VerdictXmlWriter::write_record(
                &zero_failures_record(pass, fail),
                Some("2026-04-01T12:00:00Z"),
            );
            let row = xml
                .lines()
                .find(|line| line.contains("<criterion "))
                .unwrap();
            assert!(row.contains(" mode=\"observational\""), "{row}");
            for absent in [
                "observed-rate",
                "threshold",
                "decision-rule",
                "required-pass",
            ] {
                assert!(!row.contains(absent), "{absent} on {row}");
            }
            assert!(!xml.contains("<statistics"), "{xml}");
            assert!(!xml.contains("sizing-approach"), "{xml}");
            assert!(!xml.contains("min-pass-rate"), "{xml}");
            assert!(xml.contains("<provenance origin=\"POLICY\"/>"), "{xml}");
        }
    }

    #[test]
    fn a_mixed_record_states_the_inferential_criterions_statistics() {
        let xml = VerdictXmlWriter::write_record(&mixed_record(), Some("2026-04-01T12:00:00Z"));
        assert!(xml.contains(
            "<criterion id=\"no-harmful-advice\" verdict=\"PASS\" mode=\"observational\" \
             pass=\"100\" fail=\"0\" inconclusive=\"0\" total=\"100\"/>"
        ));
        assert!(xml.contains("<statistics confidence-level=\"0.9500\""));
        assert!(xml.contains(" threshold=\"0.9100\""));
        assert!(xml.contains("<functional successes=\"97\" failures=\"3\""));
        // The inferential row states no mode: absent means inferential.
        let inferential = xml
            .lines()
            .find(|line| line.contains("id=\"well-formed\""))
            .unwrap();
        assert!(!inferential.contains(" mode="), "{inferential}");
    }

    #[test]
    fn xml_zero_failures_pass_record() {
        let xml = VerdictXmlWriter::write_record(
            &zero_failures_record(300, 0),
            Some("2026-04-01T12:00:00Z"),
        );
        assert_snapshot!(xml);
    }

    #[test]
    fn xml_zero_failures_fail_record() {
        let xml = VerdictXmlWriter::write_record(
            &zero_failures_record(2989, 11),
            Some("2026-04-01T12:00:00Z"),
        );
        assert_snapshot!(xml);
    }

    #[test]
    fn xml_mixed_record() {
        let xml = VerdictXmlWriter::write_record(&mixed_record(), Some("2026-04-01T12:00:00Z"));
        assert_snapshot!(xml);
    }

    #[test]
    fn two_rules_are_stated_on_their_rows_and_not_on_the_verdict() {
        let xml =
            VerdictXmlWriter::write_record(&two_criteria_record(), Some("2026-04-01T12:00:00Z"));
        assert!(xml.contains("decision-rule=\"compliance/exact-binomial\""));
        assert!(xml.contains("decision-rule=\"regression/fisher\""));
        assert!(xml.contains(
            "<verdict value=\"FAIL\" reason=\"failed: c_well_formed_regression: 925 of 1000 \
             &lt; cutoff 933 (regression/fisher)\"/>"
        ));
    }

    #[test]
    fn a_refused_record_carries_its_codes_in_order_and_no_value() {
        let xml = VerdictXmlWriter::write_record(&refused_record(), Some("2026-04-01T12:00:00Z"));
        assert!(xml.contains(
            "<verdict configuration-error=\"TEST_LARGER_THAN_BASELINE COMPLIANCE_INFEASIBLE\""
        ));
        assert!(!xml.contains("<verdict value="));
        assert!(xml.contains("<termination reason=\"CONFIGURATION_REFUSED\""));
        assert!(!xml.contains("<functional"));
        assert!(!xml.contains("<per-criterion>"));
    }

    #[test]
    fn a_saturated_evaluation_has_no_threshold_and_no_rank() {
        let xml =
            VerdictXmlWriter::write_record(&record_with_latency(), Some("2026-04-01T12:00:00Z"));
        let saturated = xml
            .lines()
            .find(|line| line.contains("status=\"SATURATED\""))
            .unwrap();
        assert!(!saturated.contains("threshold-ms"));
        assert!(!saturated.contains("baseline-rank"));
        assert!(saturated.contains("decision-rule=\"latency/precedence\""));
        assert!(xml.contains("verdict=\"INCONCLUSIVE\" mode=\"enforced\">"));
    }

    #[test]
    fn an_advisory_latency_dimension_is_stated_beside_the_binding_verdict() {
        let xml = VerdictXmlWriter::write_record(
            &record_with_advisory_latency(),
            Some("2026-04-01T12:00:00Z"),
        );
        assert!(xml.contains("verdict=\"FAIL\" mode=\"advisory\">"));
        assert!(
            xml.contains("status=\"FAIL\" decision-rule=\"latency/compliance-exact-binomial\"")
        );
        assert!(xml.contains("<composite value=\"PASS\" mode=\"enforced\"/>"));
        // Only the enforced functional dimension bound the verdict, and one
        // rule decided it; the advisory latency rule does not count.
        assert!(xml.contains(
            "<verdict value=\"PASS\" decision-rule=\"regression/fisher\" \
             decision-rule-version=\"1\""
        ));
        assert!(xml.contains("; latency advisory\""));
        for withdrawn in ["ADVISORY_WARN", "STRICT_FAIL", "strict", "-violations"] {
            assert!(!xml.contains(withdrawn), "{withdrawn} in:\n{xml}");
        }
    }

    #[test]
    fn an_advisory_functional_dimension_states_its_mode_on_the_composite() {
        let row = regression_row("worked_example_pass_above_cutoff", "result");
        let record = VerdictRecord::builder(
            TestIdentity::new("advisory-service"),
            Verdict::Pass,
            TestIntent::Verification,
            sample_execution(100, 100, row.pass(), row.fail()),
            FunctionalAssessment::single(row).with_mode(EnforcementMode::Advisory),
        )
        .build();
        let xml = VerdictXmlWriter::write_record(&record, Some("2026-04-01T12:00:00Z"));
        assert!(xml.contains("<composite value=\"PASS\" mode=\"advisory\"/>"));
        // No dimension bound the verdict, so no rule decided it.
        assert!(xml.contains("<verdict value=\"PASS\" reason="));
    }

    #[test]
    fn xml_two_criteria_record() {
        let xml =
            VerdictXmlWriter::write_record(&two_criteria_record(), Some("2026-04-01T12:00:00Z"));
        assert_snapshot!(xml);
    }

    #[test]
    fn xml_refused_record() {
        let xml = VerdictXmlWriter::write_record(&refused_record(), Some("2026-04-01T12:00:00Z"));
        assert_snapshot!(xml);
    }

    // -----------------------------------------------------------------------
    // Snapshot tests
    // -----------------------------------------------------------------------

    #[test]
    fn xml_pass_record() {
        let xml = VerdictXmlWriter::write_record(&pass_record(), Some("2026-04-01T12:00:00Z"));
        assert_snapshot!(xml);
    }

    #[test]
    fn xml_fail_record() {
        let xml = VerdictXmlWriter::write_record(&fail_record(), Some("2026-04-01T12:00:00Z"));
        assert_snapshot!(xml);
    }

    #[test]
    fn xml_inconclusive_covariate() {
        let xml = VerdictXmlWriter::write_record(
            &inconclusive_covariate_record(),
            Some("2026-04-01T12:00:00Z"),
        );
        assert_snapshot!(xml);
    }

    #[test]
    fn xml_with_latency() {
        let xml =
            VerdictXmlWriter::write_record(&record_with_latency(), Some("2026-04-01T12:00:00Z"));
        assert_snapshot!(xml);
    }

    #[test]
    fn xml_with_advisory_latency() {
        let xml = VerdictXmlWriter::write_record(
            &record_with_advisory_latency(),
            Some("2026-04-01T12:00:00Z"),
        );
        assert_snapshot!(xml);
    }

    #[test]
    fn xml_with_warnings() {
        let xml =
            VerdictXmlWriter::write_record(&record_with_warnings(), Some("2026-04-01T12:00:00Z"));
        assert_snapshot!(xml);
    }

    #[test]
    fn xml_suite_envelope() {
        let xml1 = VerdictXmlWriter::write_record(&pass_record(), Some("2026-04-01T12:00:00Z"));
        let xml2 = VerdictXmlWriter::write_record(&fail_record(), Some("2026-04-01T12:00:00Z"));
        let suite = VerdictXmlWriter::wrap_suite(&[xml1, xml2], Some("2026-04-01T12:00:00Z"));
        assert_snapshot!(suite);
    }

    #[test]
    fn xml_minimal_record() {
        let record = VerdictRecord::builder(
            TestIdentity::new("minimal"),
            Verdict::Pass,
            TestIntent::Verification,
            sample_execution(10, 10, 10, 0),
            FunctionalAssessment::single(CriterionRow::result(10, 0, vec![], Verdict::Pass)),
        )
        .build();
        let xml = VerdictXmlWriter::write_record(&record, Some("2026-04-01T12:00:00Z"));
        assert_snapshot!(xml);
    }

    #[test]
    fn xml_with_correlation_id() {
        let record = VerdictRecord::builder(
            TestIdentity::new("correlated-service"),
            Verdict::Pass,
            TestIntent::Verification,
            sample_execution(50, 50, 48, 2),
            FunctionalAssessment::single(CriterionRow::result(48, 2, vec![], Verdict::Pass)),
        )
        .correlation_id("run-20260419-abc123")
        .build();
        let xml = VerdictXmlWriter::write_record(&record, Some("2026-04-19T10:00:00Z"));
        assert_snapshot!(xml);
    }

    #[test]
    fn xml_with_pacing() {
        let pacing_config = PacingConfig::new()
            .max_requests_per_second(10.0)
            .max_requests_per_minute(300.0);
        let pacing_summary = PacingSummary::from_config(&pacing_config);

        let record = VerdictRecord::builder(
            TestIdentity::new("paced-service"),
            Verdict::Pass,
            TestIntent::Verification,
            sample_execution(100, 100, 95, 5),
            FunctionalAssessment::single(CriterionRow::result(95, 5, vec![], Verdict::Pass)),
        )
        .pacing(pacing_summary)
        .build();
        let xml = VerdictXmlWriter::write_record(&record, Some("2026-04-19T10:00:00Z"));
        assert_snapshot!(xml);
    }

    #[test]
    fn xml_with_environment() {
        let record = VerdictRecord::builder(
            TestIdentity::new("env-service"),
            Verdict::Pass,
            TestIntent::Verification,
            sample_execution(50, 50, 50, 0),
            FunctionalAssessment::single(CriterionRow::result(50, 0, vec![], Verdict::Pass)),
        )
        .environment(vec![
            ("cloud_provider".to_string(), "aws".to_string()),
            ("region".to_string(), "eu-west-1".to_string()),
            ("instance_type".to_string(), "m5.large".to_string()),
        ])
        .build();
        let xml = VerdictXmlWriter::write_record(&record, Some("2026-04-19T10:00:00Z"));
        assert_snapshot!(xml);
    }

    #[test]
    fn xml_with_expiration() {
        let provenance = SpecProvenance::new(ThresholdOrigin::Empirical)
            .with_spec_filename("aging-service.yaml")
            .with_expiration(ExpirationInfo::new(
                ExpirationStatus::ExpiringSoon,
                Some("2026-05-01T00:00:00Z".into()),
            ));

        let record = VerdictRecord::builder(
            TestIdentity::new("aging-service"),
            Verdict::Pass,
            TestIntent::Verification,
            sample_execution(100, 100, 92, 8),
            FunctionalAssessment::single(CriterionRow::result(92, 8, vec![], Verdict::Pass)),
        )
        .spec_provenance(provenance)
        .build();
        let xml = VerdictXmlWriter::write_record(&record, Some("2026-04-19T10:00:00Z"));
        assert_snapshot!(xml);
    }

    #[test]
    fn xml_full_record() {
        let pacing_config = PacingConfig::new().max_requests_per_second(5.0);
        let pacing_summary = PacingSummary::from_config(&pacing_config);

        // Oracle case `boundary_equal_sizes_pass_at_cutoff`: 933 of 1000
        // against a baseline of 951 of 1000, cutoff 933.
        let row = regression_row("boundary_equal_sizes_pass_at_cutoff", "result");
        let analysis = analysis_of(&row);

        let provenance = SpecProvenance::new(ThresholdOrigin::Empirical)
            .with_spec_filename("full-service.yaml")
            .with_contract_ref("SLA v2.0 §3")
            .with_expiration(ExpirationInfo::new(
                ExpirationStatus::Valid,
                Some("2026-12-31T23:59:59Z".into()),
            ));

        let baseline_prov = BaselineProvenance::new(
            "full-service.yaml",
            "2026-03-01T08:00:00Z",
            1000,
            0.951,
            analysis.threshold(),
        );

        let record = VerdictRecord::builder(
            TestIdentity::new("full-service").with_test_name("test_everything"),
            Verdict::Pass,
            TestIntent::Verification,
            sample_execution(1000, 1000, row.pass(), row.fail()),
            FunctionalAssessment::single(row),
        )
        .confidence_level(0.95)
        .statistical_analysis(analysis)
        .spec_provenance(provenance)
        .baseline_provenance(baseline_prov)
        .correlation_id("suite-run-42")
        .pacing(pacing_summary)
        .environment(vec![
            ("runtime".to_string(), "tokio".to_string()),
            ("region".to_string(), "us-east-1".to_string()),
        ])
        .warning(Warning::new("BASELINE_AGING", "Baseline is 49 days old"))
        .build();
        let xml = VerdictXmlWriter::write_record(&record, Some("2026-04-19T10:00:00Z"));
        assert_snapshot!(xml);
    }
}
