//! Numeric searches shared by declarative optimize experiments.
use super::{IterationRecord, Proposal};
use crate::spec::optimization::{Selection, Standing};
use crate::statistics::{proportion, types::ConfidenceLevel};
use serde::{Serialize, Serializer, ser::SerializeMap};

/// The family scorer registered as `pass-rate`.
pub struct PassRate;
impl super::Scorer for PassRate {
    fn score(&self, result: &super::ContractExecutionResult) -> f64 {
        super::ObservedPassRate.score(result)
    }
    fn name(&self) -> Option<&str> {
        Some("pass-rate")
    }
}

const TOLERANCE: f64 = 1e-9;

fn rounded(value: f64, scale: f64) -> f64 {
    if value.abs() < f64::MAX / scale {
        (value * scale).round_ties_even() / scale
    } else {
        value
    }
}

/// Named numeric factor passed to the typed service factory.
#[derive(Clone, Debug)]
pub struct NumericFactor {
    pub key: &'static str,
    pub value: f64,
}
impl Serialize for NumericFactor {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry(self.key, &self.value)?;
        map.end()
    }
}

/// Propose one signed linear step.
#[must_use]
pub fn linear(current: &NumericFactor, step: f64, endpoint: f64) -> Proposal<NumericFactor> {
    let next = rounded(current.value + step, 1e12);
    if (next - endpoint) * step.signum() > TOLERANCE || next.total_cmp(&current.value).is_eq() {
        Proposal::Stop(None)
    } else {
        Proposal::Next(NumericFactor {
            key: current.key,
            value: next,
        })
    }
}

// Generate at most one point per request. A tiny declared step must never
// allocate an entire grid before the experiment's iteration cap takes effect.
struct Grid {
    lo: f64,
    hi: f64,
    step: f64,
    index: u32,
    finished: bool,
}
impl Grid {
    const fn new(lo: f64, hi: f64, step: f64) -> Self {
        Self {
            lo,
            hi,
            step,
            index: 0,
            finished: false,
        }
    }
}
impl Iterator for Grid {
    type Item = f64;
    fn next(&mut self) -> Option<f64> {
        if self.finished {
            return None;
        }
        let index = self.index;
        self.index = self.index.saturating_add(1);
        if index == 0 {
            return Some(self.lo);
        }
        let raw = f64::from(index).mul_add(self.step, self.lo);
        let value = rounded(raw, 1e12).clamp(self.lo, self.hi);
        if self.hi - value <= TOLERANCE {
            self.finished = true;
            Some(self.hi)
        } else {
            Some(value)
        }
    }
}

/// Checked parameters of a refining grid.
pub struct Parameters {
    pub lo: f64,
    pub hi: f64,
    pub step: f64,
    pub min_step: f64,
    pub confidence: ConfidenceLevel,
    pub min_improvement: f64,
    pub confirmation_epochs: u32,
    pub prefer_high: bool,
}

/// One refining search, including its confirmation visits.
pub struct RefiningGrid {
    parameters: Parameters,
    grid: Grid,
    candidates: Vec<f64>,
    confirmation: Option<(f64, f64, u64)>,
}
impl RefiningGrid {
    #[must_use]
    pub const fn new(parameters: Parameters) -> Self {
        let grid = Grid::new(parameters.lo, parameters.hi, parameters.step);
        Self {
            parameters,
            grid,
            candidates: Vec::new(),
            confirmation: None,
        }
    }

    fn standings(
        &self,
        key: &str,
        history: &[IterationRecord<NumericFactor>],
    ) -> Vec<(f64, Standing)> {
        let mut rows = Vec::new();
        for &value in &self.candidates {
            let mut successes = 0;
            let mut trials = 0;
            for record in history.iter().filter(|r| {
                rounded(r.factor().value, 1e12)
                    .total_cmp(&rounded(value, 1e12))
                    .is_eq()
            }) {
                successes += record.successes();
                trials += record.trials;
            }
            if trials == 0 {
                continue;
            }
            let estimate = proportion::estimate(successes, trials, self.parameters.confidence);
            rows.push((
                value,
                Standing {
                    factors: [(key.to_owned(), value)].into(),
                    successes,
                    trials,
                    rate: estimate.point_estimate(),
                    interval_low: estimate.lower_bound(),
                    interval_high: estimate.upper_bound(),
                },
            ));
        }
        rows.sort_by(|a, b| {
            b.1.rate.total_cmp(&a.1.rate).then_with(|| {
                if self.parameters.prefer_high {
                    b.0.total_cmp(&a.0)
                } else {
                    a.0.total_cmp(&b.0)
                }
            })
        });
        rows
    }

    /// Use the evidence through the current iteration to choose the next action.
    pub fn advance(
        &mut self,
        current: &NumericFactor,
        history: &[IterationRecord<NumericFactor>],
    ) -> Proposal<NumericFactor> {
        let propose = |value| {
            Proposal::Next(NumericFactor {
                key: current.key,
                value,
            })
        };
        loop {
            if let Some((leader, challenger, remaining)) = &mut self.confirmation {
                if *remaining > 0 {
                    let value = if *remaining % 2 == 0 {
                        *leader
                    } else {
                        *challenger
                    };
                    *remaining -= 1;
                    return propose(value);
                }
            } else if let Some(value) = self.grid.next() {
                self.candidates.push(value);
                return propose(value);
            }
            let mut rows = self.standings(current.key, history);
            if rows.is_empty() {
                return Proposal::Stop(None);
            }
            let confirmed = self.confirmation.is_some();
            let (leader, standing) = &rows[0];
            let margin = self.parameters.min_improvement;
            let challenger = rows
                .iter()
                .skip(1)
                .find(|(_, row)| row.interval_high - standing.interval_low > margin);
            let half = self.grid.step / 2.0;
            if !confirmed
                && challenger.is_some()
                && half >= self.parameters.min_step - TOLERANCE
                && half > 0.0
            {
                self.grid = Grid::new(
                    self.parameters.lo.max(leader - self.grid.step),
                    self.parameters.hi.min(leader + self.grid.step),
                    half,
                );
                self.candidates.clear();
                continue;
            }
            let reason = if confirmed || challenger.is_some() {
                "min-step"
            } else {
                "no-plausible-challenger"
            };
            if !confirmed {
                if let Some(other) = challenger {
                    if self.parameters.confirmation_epochs > 0 {
                        self.confirmation = Some((
                            *leader,
                            other.0,
                            2 * u64::from(self.parameters.confirmation_epochs),
                        ));
                        self.candidates = vec![*leader, other.0];
                        continue;
                    }
                    rows = vec![rows[0].clone(), other.clone()];
                } else {
                    rows.truncate(1);
                }
            }
            let winner = usize::from(
                confirmed
                    && rows.len() == 2
                    && rows[0].1.rate - rows[1].1.rate <= margin
                    && ((rows[1].0 > rows[0].0) == self.parameters.prefer_high),
            );
            for (_, s) in &mut rows {
                s.rate = rounded(s.rate, 1e6);
                s.interval_low = rounded(s.interval_low, 1e6);
                s.interval_high = rounded(s.interval_high, 1e6);
            }
            let winner = rows[winner].1.clone();
            rows.sort_by(|a, b| a.0.total_cmp(&b.0));
            return Proposal::Stop(Some(Box::new(Selection {
                stepper: "refining-grid".into(),
                winner,
                confidence: self.parameters.confidence.value(),
                stopping_reason: reason.into(),
                confirmed,
                finalists: rows.into_iter().map(|(_, row)| row).collect(),
            })));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    #[derive(Deserialize)]
    struct Corpus {
        cases: Vec<Case>,
    }
    #[derive(Deserialize)]
    struct Case {
        name: String,
        lo: f64,
        hi: f64,
        step: f64,
        points: Vec<f64>,
    }
    #[test]
    fn bounded_walks_match_the_family_oracle() {
        let corpus: Corpus = serde_yaml::from_str(include_str!(
            "../../tests/conformance/interchange/refining-grid-points.yaml"
        ))
        .unwrap();
        for case in corpus.cases {
            let points: Vec<_> = Grid::new(case.lo, case.hi, case.step)
                .take(case.points.len() + 1)
                .collect();
            assert_eq!(points, case.points, "{}", case.name);
        }
    }
}
