//! Coalesced change notifications for subscribed clients
//! (docs/spec/11-automation-ipc.md §3.3).

use crate::shell::Shell;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

pub(super) const CHANNELS: &[&str] = &[
    "tree.changed",
    "surface.shown",
    "surface.hidden",
    "module.health",
    "settings.changed",
    "interface.health/*",
    "interface.health/<interface>",
];
pub(super) const MAX_CHANNELS: usize = 64;
const INTERFACE_HEALTH: &str = "interface.health/";
/// The least time between two `tree.changed` of one surface.
const TREE_INTERVAL: Duration = Duration::from_millis(250);

pub(super) fn is_channel(channel: &str) -> bool {
    match channel.strip_prefix(INTERFACE_HEALTH) {
        Some(interface) => !interface.is_empty() && interface.len() <= 128,
        None => CHANNELS.contains(&channel),
    }
}

#[derive(Default)]
pub(in crate::shell) struct EventState {
    trees: HashMap<String, TreeState>,
    baseline: Option<Baseline>,
    settings_changed: bool,
    check_state: bool,
}

struct TreeState {
    revision: u64,
    sent: Option<Instant>,
    waiting: bool,
}

struct Baseline {
    visible: BTreeSet<String>,
    health_revision: u64,
    modules: BTreeMap<String, Value>,
    interfaces: BTreeMap<String, Value>,
}

impl EventState {
    pub(super) fn settings_changed(&mut self) {
        self.settings_changed = true;
        self.check_state = true;
    }

    pub(super) fn take_state_check(&mut self) -> bool {
        std::mem::take(&mut self.check_state)
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.trees
            .values()
            .filter(|tree| tree.waiting)
            .filter_map(|tree| tree.sent)
            .map(|sent| sent + TREE_INTERVAL)
            .min()
    }
}

impl Shell {
    pub(super) fn emit_automation_events(&mut self, now: Instant) {
        let settings_changed = std::mem::take(&mut self.automation.events.settings_changed);
        let subscribed: BTreeSet<&str> = self
            .automation
            .connections
            .values()
            .filter(|connection| self.automation.scopes_of(connection).read)
            .flat_map(|connection| connection.channels.iter().map(String::as_str))
            .collect();
        // Nothing is told while locked. Forgetting the baseline also keeps
        // what happened behind the lock from being reported afterwards.
        if subscribed.is_empty() || self.automation_is_locked() {
            self.automation.events.trees.clear();
            self.automation.events.baseline = None;
            return;
        }

        let mut events: Vec<(String, Value)> = Vec::new();
        if settings_changed {
            events.push((
                "settings.changed".into(),
                json!({ "revision": self.control_plane_revision.as_string() }),
            ));
        }
        self.collect_tree_changes(now, subscribed.contains("tree.changed"), &mut events);
        self.collect_state_changes(&mut events);

        for (channel, data) in events {
            let every_interface = channel.starts_with(INTERFACE_HEALTH);
            for connection in self.automation.connections.values() {
                let wants = connection.channels.contains(&channel)
                    || every_interface && connection.channels.contains("interface.health/*");
                if wants && self.automation.scopes_of(connection).read {
                    connection.outbox.notify(
                        "automation.event",
                        json!({ "channel": channel, "data": data }),
                    );
                }
            }
        }
    }

    fn collect_tree_changes(
        &mut self,
        now: Instant,
        subscribed: bool,
        events: &mut Vec<(String, Value)>,
    ) {
        if !subscribed {
            self.automation.events.trees.clear();
            return;
        }
        let mut trees = std::mem::take(&mut self.automation.events.trees);
        let mut current = HashMap::new();
        for index in 0..self.components.len() {
            if !self.automation_sees(index) {
                continue;
            }
            let runtime = &self.components[index];
            let Some(frame) = runtime.component.semantic_frame() else {
                continue;
            };
            let surface = runtime.surface_id.to_string();
            let revision = frame.revision();
            let mut tree = trees.remove(&surface).unwrap_or(TreeState {
                revision,
                sent: None,
                waiting: false,
            });
            if tree.revision != revision {
                // A popover's nodes are not part of its owner's semantic diff,
                // and neither is a frame that was skipped.
                tree.waiting |= !frame.semantic_diff().is_empty()
                    || !runtime.children.is_empty()
                    || tree.revision.checked_add(1) != Some(revision);
                tree.revision = revision;
            }
            let due = tree
                .sent
                .is_none_or(|sent| now.duration_since(sent) >= TREE_INTERVAL);
            if tree.waiting && due {
                tree.waiting = false;
                tree.sent = Some(now);
                events.push(("tree.changed".into(), json!({ "surface": surface })));
            }
            current.insert(surface, tree);
        }
        self.automation.events.trees = current;
    }

    fn collect_state_changes(&mut self, events: &mut Vec<(String, Value)>) {
        let visible: BTreeSet<String> = (0..self.components.len())
            .filter(|index| self.automation_sees(*index))
            .map(|index| self.components[index].surface_id.to_string())
            .collect();
        let health_revision = self.module_health.revision();
        let previous = self.automation.events.baseline.take();
        let unchanged_health = previous
            .as_ref()
            .filter(|previous| previous.health_revision == health_revision);
        let (modules, interfaces) = match unchanged_health {
            Some(previous) => (previous.modules.clone(), previous.interfaces.clone()),
            None => (
                by_name(self.module_health.published_modules(), "module_id"),
                by_name(self.module_health.published_interfaces(), "interface"),
            ),
        };
        // The first pass after a subscription only records where things stand.
        if let Some(previous) = previous {
            for surface in visible.difference(&previous.visible) {
                events.push(("surface.shown".into(), json!({ "surface": surface })));
            }
            for surface in previous.visible.difference(&visible) {
                events.push(("surface.hidden".into(), json!({ "surface": surface })));
            }
            for (module, record) in changed(&previous.modules, &modules) {
                events.push((
                    "module.health".into(),
                    json!({ "module": module, "health": record }),
                ));
            }
            for (interface, record) in changed(&previous.interfaces, &interfaces) {
                events.push((
                    format!("{INTERFACE_HEALTH}{interface}"),
                    json!({ "interface": interface, "health": record }),
                ));
            }
        }
        self.automation.events.baseline = Some(Baseline {
            visible,
            health_revision,
            modules,
            interfaces,
        });
    }
}

fn by_name(records: Value, field: &str) -> BTreeMap<String, Value> {
    let Value::Array(records) = records else {
        return BTreeMap::new();
    };
    records
        .into_iter()
        .filter_map(|record| Some((record.get(field)?.as_str()?.to_string(), record)))
        .collect()
}

/// Entries of `now` that differ from `before`; one that left the list, which
/// holds only what is unhealthy, is reported as `null`.
fn changed<'a>(
    before: &'a BTreeMap<String, Value>,
    now: &'a BTreeMap<String, Value>,
) -> Vec<(&'a String, &'a Value)> {
    now.iter()
        .filter(|(name, record)| before.get(*name) != Some(record))
        .chain(
            before
                .keys()
                .filter(|name| !now.contains_key(*name))
                .map(|name| (name, &Value::Null)),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_are_a_closed_list() {
        assert!(is_channel("tree.changed") && is_channel("interface.health/*"));
        assert!(is_channel("interface.health/mesh.audio"));
        assert!(!is_channel("interface.health/") && !is_channel("mesh.audio"));
    }

    #[test]
    fn a_record_that_left_the_unhealthy_list_is_reported_as_null() {
        let before = by_name(
            json!([{ "module_id": "a", "x": 1 }, { "module_id": "b" }]),
            "module_id",
        );
        let now = by_name(json!([{ "module_id": "a", "x": 2 }]), "module_id");
        let changes: Vec<_> = changed(&before, &now)
            .into_iter()
            .map(|(name, record)| (name.as_str(), record.is_null()))
            .collect();
        assert_eq!(changes, [("a", false), ("b", true)]);
    }
}
