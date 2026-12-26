use std::time::{Duration, Instant};

/// Time since the process was started, at the kernel's clock-tick resolution.
pub(in crate::shell) fn process_age() -> Option<Duration> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let fields = stat.rsplit_once(") ")?.1;
    let start_ticks: f64 = fields.split_whitespace().nth(19)?.parse().ok()?;
    let uptime: f64 = std::fs::read_to_string("/proc/uptime")
        .ok()?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    // SAFETY: sysconf has no preconditions.
    let ticks_per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
    (ticks_per_second > 0.0)
        .then(|| Duration::from_secs_f64((uptime - start_ticks / ticks_per_second).max(0.0)))
}

/// Elapsed-time markers for one startup or profile switch, logged under the
/// `mesh_timeline` target so a run can be broken down by phase from the log.
#[derive(Debug)]
pub(in crate::shell) struct PhaseTimeline {
    label: String,
    origin: Instant,
    last: Instant,
    painted: bool,
    first_painted: std::collections::HashSet<String>,
    /// Lines held back until [`Self::flush`], so a shell built only for a
    /// CLI query logs nothing.
    held: Option<Vec<String>>,
}

impl PhaseTimeline {
    pub(in crate::shell) fn start(label: impl Into<String>) -> Self {
        let now = Instant::now();
        Self {
            label: label.into(),
            origin: now,
            last: now,
            painted: false,
            first_painted: Default::default(),
            held: None,
        }
    }

    /// A timeline measured from process start whose lines wait for
    /// [`Self::flush`].
    pub(in crate::shell) fn held_since_exec(label: impl Into<String>) -> Self {
        let now = Instant::now();
        let origin = process_age()
            .and_then(|age| now.checked_sub(age))
            .unwrap_or(now);
        Self {
            label: label.into(),
            origin,
            last: origin,
            painted: false,
            first_painted: Default::default(),
            held: Some(Vec::new()),
        }
    }

    pub(in crate::shell) fn mark(&mut self, phase: &str) {
        let now = Instant::now();
        let line = format!(
            "{}: {phase} at {:.1} ms (+{:.1} ms)",
            self.label,
            now.duration_since(self.origin).as_secs_f64() * 1e3,
            now.duration_since(self.last).as_secs_f64() * 1e3,
        );
        self.last = now;
        match self.held.as_mut() {
            Some(held) => held.push(line),
            None => tracing::info!(target: "mesh_timeline", "{line}"),
        }
    }

    pub(in crate::shell) fn flush(&mut self) {
        for line in self.held.take().into_iter().flatten() {
            tracing::info!(target: "mesh_timeline", "{line}");
        }
    }
}

impl super::Shell {
    pub(in crate::shell) fn mark_startup(&mut self, phase: &str) {
        if let Some(timeline) = self.startup_timeline.as_mut() {
            timeline.mark(phase);
        }
    }

    pub(in crate::shell) fn mark_switch(&mut self, phase: &str) {
        if let Some(timeline) = self.switch_timeline.as_mut() {
            timeline.mark(phase);
        }
    }

    /// Marks the first turn on which every visible surface has painted.
    pub(in crate::shell) fn mark_startup_painted(&mut self) {
        if self
            .startup_timeline
            .as_ref()
            .is_none_or(|timeline| timeline.painted)
        {
            return;
        }
        let mut visible = 0;
        let mut waiting = false;
        let mut newly_painted = Vec::new();
        for runtime in &self.components {
            if self.surface_is_effectively_visible(&runtime.surface_id) {
                if !runtime.painted {
                    waiting = true;
                    continue;
                }
                visible += 1;
                newly_painted.push(runtime.surface_id.clone());
            }
        }
        if let Some(timeline) = self.startup_timeline.as_mut() {
            for surface_id in newly_painted {
                if timeline.first_painted.insert(surface_id.clone()) {
                    timeline.mark(&format!("painted {surface_id}"));
                }
            }
        }
        if waiting {
            return;
        }
        if let Some(timeline) = self.startup_timeline.as_mut() {
            timeline.painted = true;
            timeline.mark(&format!("all {visible} visible surfaces painted"));
        }
    }

    /// Ends the startup timeline once idle prewarm has nothing left to paint.
    pub(in crate::shell) fn finish_startup_timeline(&mut self) {
        if self
            .startup_timeline
            .as_ref()
            .is_some_and(|timeline| timeline.painted)
            && let Some(mut timeline) = self.startup_timeline.take()
        {
            timeline.mark("hidden surfaces prewarmed");
            mesh_core_icon::warm_host_theme_index(&self.resource_snapshot.host_catalog);
        }
    }
}

/// How long after its input an interaction's stages and first commits are
/// still attributed to it.
pub(in crate::shell) const INTERACTION_WINDOW: Duration = Duration::from_secs(2);

/// Input-to-commit trace of pointer presses, scrolls, motion and key
/// presses, enabled by `MESH_INPUT_LATENCY`. Each input starts a new
/// interaction; profiling stages and each surface's first committed frame
/// within [`INTERACTION_WINDOW`] are logged under `mesh_timeline` relative
/// to the input's dispatch.
#[derive(Debug, Default)]
pub(in crate::shell) struct InteractionTracer {
    next_seq: u64,
    active: Option<Interaction>,
}

#[derive(Debug)]
struct Interaction {
    seq: u64,
    kind: &'static str,
    origin: Instant,
    committed: std::collections::HashSet<std::sync::Arc<str>>,
}

impl InteractionTracer {
    pub(in crate::shell) fn from_env() -> Option<Self> {
        std::env::var_os("MESH_INPUT_LATENCY").map(|_| Self::default())
    }

    pub(in crate::shell) fn begin(&mut self, kind: &'static str, surface_id: &str) {
        self.next_seq += 1;
        let interaction = Interaction {
            seq: self.next_seq,
            kind,
            origin: Instant::now(),
            committed: Default::default(),
        };
        tracing::info!(
            target: "mesh_timeline",
            "interaction #{} {kind} on {surface_id}",
            interaction.seq
        );
        self.active = Some(interaction);
    }

    fn live(&mut self) -> Option<&mut Interaction> {
        self.active
            .as_mut()
            .filter(|interaction| interaction.origin.elapsed() < INTERACTION_WINDOW)
    }

    pub(in crate::shell) fn mark(&mut self, what: impl FnOnce() -> String) {
        if let Some(interaction) = self.live() {
            tracing::info!(
                target: "mesh_timeline",
                "interaction #{} {}: {} at {:.2} ms",
                interaction.seq,
                interaction.kind,
                what(),
                interaction.origin.elapsed().as_secs_f64() * 1e3,
            );
        }
    }

    pub(in crate::shell) fn stage(&mut self, surface_id: &str, stage: &str, duration: Duration) {
        self.mark(|| {
            format!(
                "stage {stage} {surface_id} {:.3} ms",
                duration.as_secs_f64() * 1e3
            )
        });
    }

    /// Logs a surface's first commit after the input, with the compositor's
    /// verdict.
    pub(in crate::shell) fn commit(
        &mut self,
        sample: &mesh_core_presentation::PresentationSample,
    ) {
        let Some(interaction) = self.live() else {
            return;
        };
        if sample.submitted_at < interaction.origin {
            return;
        }
        let Some(commit) = sample.committed_at.checked_duration_since(interaction.origin) else {
            return;
        };
        if interaction.committed.contains(&sample.surface_id) {
            return;
        }
        if !sample.discarded {
            interaction.committed.insert(sample.surface_id.clone());
        }
        let (verdict, elapsed) = if let Some(displayed) = sample.presented_at {
            ("presented", displayed.saturating_duration_since(interaction.origin))
        } else {
            (if sample.discarded { "discarded" } else { "feedback" }, commit + sample.commit_to_event)
        };
        tracing::info!(
            target: "mesh_timeline",
            "interaction #{} {}: first commit {} at {:.2} ms, {} at {:.2} ms",
            interaction.seq,
            interaction.kind,
            sample.surface_id,
            commit.as_secs_f64() * 1e3,
            verdict,
            elapsed.as_secs_f64() * 1e3,
        );
    }
}
