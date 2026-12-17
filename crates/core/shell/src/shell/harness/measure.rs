//! Work a test action causes, captured from the shell profiler and summarized
//! across repeated runs.

use std::collections::BTreeMap;

use mesh_core_debug::ProfilingStage;
use serde::Serialize;

use super::ComponentHarness;
use crate::shell::runtime::profiling::CapturedRecord;

/// One run of a measured action: every frame the shell rendered for the
/// surface under test from the action until the surface settled.
#[derive(Debug, Clone, Default)]
pub struct Sample {
    pub frames: u64,
    pub total_micros: u64,
    pub stage_micros: BTreeMap<&'static str, u64>,
    pub node_visits: BTreeMap<String, u64>,
}

/// Minimum, median and maximum of one metric across measured runs.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Spread {
    pub min: f64,
    pub median: f64,
    pub max: f64,
}

impl Spread {
    fn of(mut values: Vec<f64>) -> Self {
        if values.is_empty() {
            return Self {
                min: 0.0,
                median: 0.0,
                max: 0.0,
            };
        }
        values.sort_by(f64::total_cmp);
        let middle = values.len() / 2;
        let median = if values.len() % 2 == 0 {
            (values[middle - 1] + values[middle]) / 2.0
        } else {
            values[middle]
        };
        Self {
            min: values[0],
            median,
            max: values[values.len() - 1],
        }
    }
}

/// A measured action summarized across its runs (warm-up runs excluded).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Measurement {
    pub label: String,
    pub runs: usize,
    pub frames: Spread,
    /// Shell-side milliseconds spent rendering the surface, summed over a
    /// run's frames: script effects, build, style, layout and paint.
    pub render_ms: Spread,
    /// Milliseconds per profiling stage, summed over a run's frames; stages
    /// that never took a measurable time are left out.
    pub stages_ms: BTreeMap<String, Spread>,
    /// Nodes examined over all passes, summed over a run's frames.
    pub visits: Spread,
    /// Nodes examined per pass, summed over a run's frames; passes that
    /// examined nothing are left out.
    pub node_visits: BTreeMap<String, Spread>,
}

impl Measurement {
    pub fn summarize(label: &str, samples: &[Sample]) -> Self {
        let spread =
            |value: &dyn Fn(&Sample) -> f64| Spread::of(samples.iter().map(value).collect());
        let stages = samples
            .iter()
            .flat_map(|sample| sample.stage_micros.keys().copied())
            .collect::<std::collections::BTreeSet<_>>();
        let passes = samples
            .iter()
            .flat_map(|sample| sample.node_visits.keys().cloned())
            .collect::<std::collections::BTreeSet<_>>();
        Self {
            label: label.to_string(),
            runs: samples.len(),
            frames: spread(&|sample| sample.frames as f64),
            visits: spread(&|sample| sample.node_visits.values().sum::<u64>() as f64),
            render_ms: spread(&|sample| sample.total_micros as f64 / 1000.0),
            stages_ms: stages
                .into_iter()
                .map(|stage| {
                    let spread = spread(&|sample| {
                        sample.stage_micros.get(stage).copied().unwrap_or(0) as f64 / 1000.0
                    });
                    (stage.to_string(), spread)
                })
                .filter(|(_, spread)| spread.max > 0.0)
                .collect(),
            node_visits: passes
                .into_iter()
                .map(|pass| {
                    let spread = spread(&|sample| {
                        sample.node_visits.get(&pass).copied().unwrap_or(0) as f64
                    });
                    (pass, spread)
                })
                .filter(|(_, spread)| spread.max > 0.0)
                .collect(),
        }
    }
}

impl ComponentHarness {
    /// Settle outstanding work, then start capturing profiler records.
    pub fn begin_sample(&mut self) -> Result<(), super::HarnessError> {
        self.settle()?;
        self.shell.debug.profiling_enabled = true;
        self.shell.profiling.capture = Some(Vec::new());
        Ok(())
    }

    /// Settle the work the action caused and summarize what was captured
    /// for the surface under test.
    pub fn end_sample(&mut self) -> Result<Sample, super::HarnessError> {
        self.settle()?;
        let records = self.shell.profiling.capture.take().unwrap_or_default();
        self.shell.debug.profiling_enabled = false;
        let mut sample = Sample::default();
        for record in records {
            match record {
                CapturedRecord::Stage {
                    surface_id,
                    stage,
                    micros,
                    ..
                } if surface_id == self.surface_id => {
                    if stage == ProfilingStage::TotalSurfaceRender {
                        sample.frames += 1;
                        sample.total_micros += micros;
                    } else {
                        *sample.stage_micros.entry(stage.label()).or_default() += micros;
                    }
                }
                CapturedRecord::Invalidation {
                    surface_id,
                    node_visits,
                    ..
                } if surface_id == self.surface_id => {
                    for (pass, visits) in node_visits {
                        *sample.node_visits.entry(pass).or_default() += visits;
                    }
                }
                _ => {}
            }
        }
        Ok(sample)
    }
}

#[cfg(test)]
mod tests {
    use super::Spread;

    #[test]
    fn spread_takes_the_middle_pair_for_even_runs() {
        let spread = Spread::of(vec![4.0, 1.0, 3.0, 2.0]);
        assert_eq!(
            spread,
            Spread {
                min: 1.0,
                median: 2.5,
                max: 4.0
            }
        );
    }
}
