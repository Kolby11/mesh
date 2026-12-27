//! The accessibility check behind `mesh-shell doctor --accessibility` and a
//! component test's `ui:accessibility_issues()`: the tree audit of
//! `mesh-core-interaction` plus what only driving the surface shows — whether
//! Tab gets everywhere, gets out again, and leaves a visible focus.

use super::component::{ComponentHarness, HarnessError};
use super::profiles::{
    BootFailure, BootedProfile, LocalePreferencesGuard, ProfileSandbox, settle_shell, tick_shell,
};
use crate::shell::{Shell, ShellRunError, SourcedRequest};
use mesh_core_elements::{NodeState, WidgetNode, normalize_accessibility_with_validated_structure};
use mesh_core_interaction::{
    AccessibilityFinding, AccessibilitySeverity, audit_accessibility, collect_focus_traversal,
    find_node_by_key, focus_is_visible, node_is_source,
};
use mesh_core_presentation::{KeyMods, WindowEvent, WindowKeyEvent};
use mesh_core_scripting::clock::ManualClock;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Longer than any entrance or focus transition a module ships.
const SETTLED: Duration = Duration::from_millis(700);
/// Presses after which a walk stops: enough for the longest settings page.
const MAX_TAB_STOPS: usize = 400;

/// One defect and every place it shows.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct AccessibilityIssue {
    pub module: String,
    #[serde(flatten)]
    pub finding: AccessibilityFinding,
    /// Profiles that show it.
    pub profiles: BTreeSet<String>,
}

/// What `mesh-shell doctor --accessibility` found in the running trees.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct AccessibilityReport {
    pub profiles: usize,
    pub surfaces: usize,
    pub popovers: usize,
    /// Profiles that did not come up, with the reason.
    pub failed: BTreeMap<String, String>,
    pub issues: Vec<AccessibilityIssue>,
}

/// Boot each profile in a private testing shell and check every root, shown
/// or hidden, and every popover its triggers open. An empty `only` checks all
/// profiles.
pub fn check_accessibility(
    graph_path: &Path,
    only: &[String],
) -> Result<AccessibilityReport, HarnessError> {
    let sandbox = ProfileSandbox::prepare(graph_path)?;
    if let Some(unknown) = only
        .iter()
        .find(|profile| !sandbox.profile_ids.contains(profile))
    {
        return Err(HarnessError::Setup(format!("no profile named {unknown}")));
    }
    let _locale_preferences = LocalePreferencesGuard::capture();
    let mut report = AccessibilityReport::default();
    let mut issues: BTreeMap<(String, &'static str, String, String), AccessibilityIssue> =
        BTreeMap::new();
    for profile in &sandbox.profile_ids {
        if !only.is_empty() && !only.contains(profile) {
            continue;
        }
        let mut booted = match BootedProfile::boot(&sandbox.sandbox_config, profile, None) {
            Ok(booted) => booted,
            Err(BootFailure::Recovery(error) | BootFailure::Failed(error)) => {
                report.failed.insert(profile.clone(), error);
                continue;
            }
        };
        report.profiles += 1;
        let surfaces: Vec<String> = booted
            .shell
            .components
            .iter()
            .map(|runtime| runtime.surface_id.clone())
            .collect();
        for surface in surfaces {
            let shown = booted.visible_surfaces.contains(&surface);
            let checked = SurfaceCheck {
                shell: &mut booted.shell,
                clock: &booted.clock,
                surface_id: &surface,
            }
            .run(shown);
            let checked = match checked {
                Ok(checked) => checked,
                Err(error) => {
                    report
                        .failed
                        .insert(format!("{profile} {surface}"), error.to_string());
                    continue;
                }
            };
            report.surfaces += 1;
            report.popovers += checked.popovers;
            let module = surface.split('#').next().unwrap_or(&surface).to_string();
            for finding in checked.findings {
                let place = finding
                    .element
                    .clone()
                    .unwrap_or_else(|| finding.key.clone());
                issues
                    .entry((module.clone(), finding.rule, finding.tag.clone(), place))
                    .or_insert_with(|| AccessibilityIssue {
                        module: module.clone(),
                        finding,
                        profiles: BTreeSet::new(),
                    })
                    .profiles
                    .insert(profile.clone());
            }
        }
    }
    report.issues = issues.into_values().collect();
    Ok(report)
}

struct Checked {
    findings: Vec<AccessibilityFinding>,
    popovers: usize,
}

struct SurfaceCheck<'a> {
    shell: &'a mut Shell,
    clock: &'a ManualClock,
    surface_id: &'a str,
}

impl SurfaceCheck<'_> {
    fn run(&mut self, shown: bool) -> Result<Checked, HarnessError> {
        if !shown {
            self.set_visible(true)?;
        }
        self.rest()?;
        let mut findings = audit_surface(self.shell, self.surface_id);
        findings.extend(self.walk_tab_order()?);
        let mut popovers = 0;
        for (popover, trigger) in self.popover_triggers() {
            self.act(&trigger, "click")?;
            self.rest()?;
            if !self.has_child(&popover) {
                continue;
            }
            popovers += 1;
            findings.extend(audit_surface(self.shell, self.surface_id));
            findings.extend(self.walk_tab_order()?);
            self.press("Escape", KeyMods::default())?;
            self.rest()?;
            if self.has_child(&popover) {
                self.act(&trigger, "click")?;
                self.rest()?;
            }
        }
        if !shown {
            self.set_visible(false)?;
        }
        Ok(Checked { findings, popovers })
    }

    fn set_visible(&mut self, visible: bool) -> Result<(), ShellRunError> {
        let mut requests = self
            .shell
            .set_surface_visibility_now(self.surface_id.to_string(), visible)?;
        self.shell.drain_requests(&mut requests)?;
        settle_shell(self.shell)
    }

    /// Let transitions finish, so nothing is judged halfway through one.
    fn rest(&mut self) -> Result<(), ShellRunError> {
        for _ in 0..2 {
            self.clock.advance(SETTLED / 2);
            tick_shell(self.shell)?;
        }
        Ok(())
    }

    fn act(&mut self, key: &str, action: &str) -> Result<(), HarnessError> {
        let Some(runtime) = self
            .shell
            .components
            .iter_mut()
            .find(|runtime| runtime.surface_id == self.surface_id)
        else {
            return Ok(());
        };
        let origin = runtime.effect_origin();
        if let Some(requests) =
            runtime
                .component
                .apply_element_action(key, action, serde_json::json!([]))
        {
            let mut requests: VecDeque<SourcedRequest> = origin.attribute(requests?).collect();
            self.shell.drain_requests(&mut requests)?;
        }
        Ok(settle_shell(self.shell)?)
    }

    fn press(&mut self, key: &str, mods: KeyMods) -> Result<(), ShellRunError> {
        self.shell.claim_keyboard_focus_for_surface(self.surface_id);
        let surface_id: Arc<str> = Arc::from(self.surface_id);
        for event in [
            WindowKeyEvent::Pressed(key.to_string(), mods),
            WindowKeyEvent::Released(key.to_string()),
        ] {
            self.shell
                .pending_wayland_events
                .push_back(WindowEvent::Key {
                    surface_id: surface_id.clone(),
                    event,
                });
        }
        self.shell.dispatch_wayland()?;
        settle_shell(self.shell)
    }

    fn has_child(&self, node_key: &str) -> bool {
        component(self.shell, self.surface_id).is_some_and(|runtime| {
            runtime
                .children
                .iter()
                .any(|child| child.node_key == node_key && child.closing_until.is_none())
        })
    }

    /// Closed popovers with the element that opens them.
    fn popover_triggers(&self) -> Vec<(String, String)> {
        fn collect(root: &WidgetNode, node: &WidgetNode, found: &mut Vec<(String, String)>) {
            if let Some(anchor) = node.popover_anchor_reference()
                && !node.is_popover_open()
                && let Some(popover) = node.mesh_key()
                && let Some(trigger) = find_reference(root, anchor)
            {
                found.push((popover.to_string(), trigger.to_string()));
            }
            for child in &node.children {
                collect(root, child, found);
            }
        }
        let mut found = Vec::new();
        if let Some(tree) = tree(self.shell, self.surface_id) {
            collect(tree, tree, &mut found);
        }
        found
    }

    /// Tab through the surface once around.
    fn walk_tab_order(&mut self) -> Result<Vec<AccessibilityFinding>, ShellRunError> {
        let mut findings = Vec::new();
        let stops: Vec<String> = trees(self.shell, self.surface_id)
            .iter()
            .flat_map(|(_, tree)| collect_focus_traversal(tree))
            .collect();
        if stops.is_empty() {
            return Ok(findings);
        }
        let mut visited: Vec<String> = Vec::new();
        for _ in 0..(stops.len() + 1).min(MAX_TAB_STOPS) {
            let before = trees(self.shell, self.surface_id);
            self.press("Tab", KeyMods::default())?;
            self.rest()?;
            let after = trees(self.shell, self.surface_id);
            // The surface's own tree holds the popups too, so ask those first.
            let Some((holder, focused)) = after
                .iter()
                .rev()
                .find_map(|(_, tree)| focused_node(tree).map(|focused| (tree, focused)))
            else {
                break;
            };
            let key = focused.mesh_key().unwrap_or_default().to_string();
            // A popup keeps its own Tab cycle; the surface's other stops do not count.
            let missed = collect_focus_traversal(holder)
                .into_iter()
                .find(|stop| !visited.contains(stop));
            if let (true, Some(missed)) = (visited.last() == Some(&key), missed) {
                findings.push(AccessibilityFinding::new(
                    "keyboard_trap",
                    AccessibilitySeverity::Error,
                    focused,
                    None,
                    format!("Tab does not leave this element; it never gets to {missed}"),
                ));
                break;
            }
            if visited.contains(&key) {
                break;
            }
            let shown = before.iter().zip(&after).all(|((_, before), (_, after))| {
                find_node_by_key(before, &key)
                    .is_none_or(|rest| rest.state.contains(NodeState::FOCUSED))
                    || focus_is_visible(before, after, &key, visited.last().map(String::as_str))
            });
            if !shown {
                findings.push(AccessibilityFinding::new(
                    "hidden_focus",
                    AccessibilitySeverity::Error,
                    focused,
                    Some("outline"),
                    "looks the same with and without the keyboard focus; keep the platform outline or style :focus-visible".to_string(),
                ));
            }
            visited.push(key);
        }
        Ok(findings)
    }
}

fn component<'a>(shell: &'a Shell, surface_id: &str) -> Option<&'a crate::shell::ComponentRuntime> {
    shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == surface_id)
}

fn tree<'a>(shell: &'a Shell, surface_id: &str) -> Option<&'a WidgetNode> {
    component(shell, surface_id)?.component.last_widget_tree()
}

/// The surface's own tree, then each open child surface's subtree projected as
/// the root it is on screen, with the key of its popover.
fn trees(shell: &Shell, surface_id: &str) -> Vec<(Option<String>, WidgetNode)> {
    let Some(runtime) = component(shell, surface_id) else {
        return Vec::new();
    };
    let Some(tree) = runtime.component.last_widget_tree() else {
        return Vec::new();
    };
    let mut trees = vec![(None, tree.clone())];
    for child in &runtime.children {
        let padding = (
            child.content_padding.0 as f32,
            child.content_padding.1 as f32,
        );
        if let Some(mut subtree) = runtime
            .component
            .child_surface_debug_tree(&child.node_key, padding)
        {
            normalize_accessibility_with_validated_structure(&mut subtree);
            trees.push((Some(child.node_key.clone()), subtree));
        }
    }
    trees
}

fn audit_surface(shell: &Shell, surface_id: &str) -> Vec<AccessibilityFinding> {
    trees(shell, surface_id)
        .iter()
        .flat_map(|(popover, tree)| {
            let mut findings = audit_accessibility(tree);
            // A popover takes its trigger's name, which its own subtree lacks.
            if popover.is_some() && tree.popover_anchor_reference().is_some() {
                let root = tree.mesh_key().unwrap_or_default();
                findings
                    .retain(|finding| finding.rule != "unlabelled_dialog" || finding.key != root);
            }
            findings
        })
        .collect()
}

fn focused_node(node: &WidgetNode) -> Option<&WidgetNode> {
    if node.state.contains(NodeState::FOCUSED) && !node_is_source(node, &["surface"]) {
        return Some(node);
    }
    node.children.iter().find_map(focused_node)
}

/// The key of the element an `id`, `ref` or key reference names.
fn find_reference<'a>(node: &'a WidgetNode, reference: &str) -> Option<&'a str> {
    use mesh_core_elements::Prop;
    let named = node.mesh_key() == Some(reference)
        || node.bind_this() == Some(reference)
        || [Prop::Id, Prop::Ref]
            .into_iter()
            .any(|prop| node.attributes.get(prop).is_some_and(|id| id == reference));
    if named {
        return node.mesh_key();
    }
    node.children
        .iter()
        .find_map(|child| find_reference(child, reference))
}

impl ComponentHarness {
    /// Accessibility defects of the mounted surface and its open child
    /// surfaces as they are now. With `keyboard` the check also tabs through
    /// the surface once, which moves the focus.
    pub fn accessibility_issues(
        &mut self,
        keyboard: bool,
    ) -> Result<Vec<AccessibilityFinding>, HarnessError> {
        let (shell, clock, surface_id) = self.accessibility_parts();
        let mut check = SurfaceCheck {
            shell,
            clock,
            surface_id,
        };
        let mut findings = audit_surface(check.shell, check.surface_id);
        if keyboard {
            findings.extend(check.walk_tab_order()?);
        }
        Ok(findings)
    }
}
