//! User layout preferences (`shell.layout.*`): choices about where things
//! sit that belong to the user rather than to a layout.
//!
//! Every key resolves through three layers, lowest first: the layout's own
//! design (its composition), the user's default in the shared settings
//! document, and a per-shell override in that profile's settings. Each key
//! has an "as designed" value that hands the decision back to the layout.

use mesh_core_config::{BannerPosition, DockSide, LayoutSettings};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// What a root surface is to the user, for placement rules and pickers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShellRole {
    Dock,
    Panel,
    Notifications,
    Dashboard,
    /// A desktop root that paints the selected backdrop image.
    Wallpaper,
}

impl ShellRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dock => "dock",
            Self::Panel => "panel",
            Self::Notifications => "notifications",
            Self::Dashboard => "dashboard",
            Self::Wallpaper => "wallpaper",
        }
    }
}

/// One active root of a composition as the layout designed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutRoot {
    pub id: String,
    pub role: Option<ShellRole>,
    /// The canonical screen edge of a layer surface; `None` for a window or
    /// lock surface, which the shell does not place.
    pub anchor: Option<&'static str>,
    /// The user placed this root themselves in the profile, so no preference
    /// moves it.
    pub pinned: bool,
}

/// A composition's roots as designed, before layout preferences.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileLayoutDesign {
    pub roots: Vec<LayoutRoot>,
    /// Roots whose anchor is their module's own default: the composition
    /// placed nothing, so a per-instance anchor in the shared settings is the
    /// user's placement.
    pub module_anchored: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutPreferenceDiagnostic {
    pub code: &'static str,
    pub message: String,
}

/// Which layer supplied a layout preference's effective value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutPreferenceSource {
    /// Neither user layer sets it: the layout's design applies.
    Layout,
    /// The shared settings document, for every shell.
    Global,
    /// The active profile's settings.
    Profile,
}

impl LayoutPreferenceSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Layout => "layout",
            Self::Global => "global",
            Self::Profile => "profile",
        }
    }
}

fn mirrored(anchor: &'static str) -> &'static str {
    match anchor {
        "left" => "right",
        "right" => "left",
        "top-left" => "top-right",
        "top-right" => "top-left",
        "bottom-left" => "bottom-right",
        "bottom-right" => "bottom-left",
        other => other,
    }
}

/// Apply the user's layout preferences to a composition's designed roots.
///
/// `dock_side`: when the root with role `dock` sits on a side edge other
/// than the preferred one, every unpinned root's left/right anchor is
/// mirrored, so a column designed opposite the dock stays opposite. Top and
/// bottom anchors never move. Docks designed on both sides leave the layout
/// alone and report `dock_side_ambiguous`.
///
/// `banner_position` then places unpinned layer roots with the notifications
/// role in the requested corner, independent of the dock side.
pub fn apply_layout_preferences(
    roots: Vec<LayoutRoot>,
    settings: &LayoutSettings,
) -> (Vec<LayoutRoot>, Vec<LayoutPreferenceDiagnostic>) {
    let (mut placed, diagnostics) = place_dock(roots, settings.dock_side);
    if settings.banner_position != BannerPosition::Layout {
        for root in &mut placed {
            if !root.pinned && root.role == Some(ShellRole::Notifications) && root.anchor.is_some() {
                root.anchor = Some(settings.banner_position.as_str());
            }
        }
    }
    (placed, diagnostics)
}

fn place_dock(
    mut roots: Vec<LayoutRoot>,
    side: DockSide,
) -> (Vec<LayoutRoot>, Vec<LayoutPreferenceDiagnostic>) {
    let preferred = match side {
        DockSide::Layout => return (roots, Vec::new()),
        DockSide::Left => "left",
        DockSide::Right => "right",
    };
    let dock_sides = roots
        .iter()
        .filter(|root| root.role == Some(ShellRole::Dock))
        .filter_map(|root| root.anchor)
        .filter(|anchor| matches!(*anchor, "left" | "right"))
        .collect::<BTreeSet<_>>();
    if dock_sides.len() > 1 {
        let docks = roots
            .iter()
            .filter(|root| root.role == Some(ShellRole::Dock))
            .map(|root| root.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        return (
            roots,
            vec![LayoutPreferenceDiagnostic {
                code: "dock_side_ambiguous",
                message: format!(
                    "shell.layout.dock_side is '{preferred}', but this layout has docks on both sides ({docks}); the layout is left as designed"
                ),
            }],
        );
    }
    if dock_sides.first().is_none_or(|side| *side == preferred) {
        return (roots, Vec::new());
    }
    for root in roots.iter_mut().filter(|root| !root.pinned) {
        root.anchor = root.anchor.map(mirrored);
    }
    (roots, Vec::new())
}

/// The `shell.layout` section and the layer `dock_side` came from, given the
/// shared settings document and the active profile's own `shell` settings.
pub fn dock_side_source(
    shared_shell: &serde_json::Value,
    profile_shell: Option<&serde_json::Value>,
) -> LayoutPreferenceSource {
    layout_preference_source("dock_side", shared_shell, profile_shell)
}

/// Which user layer supplied the layout preference, or the layout's own design.
pub fn layout_preference_source(
    key: &str,
    shared_shell: &serde_json::Value,
    profile_shell: Option<&serde_json::Value>,
) -> LayoutPreferenceSource {
    let sets = |shell: &serde_json::Value| {
        shell
            .get("layout")
            .and_then(|layout| layout.get(key))
            .is_some()
    };
    if profile_shell.is_some_and(sets) {
        LayoutPreferenceSource::Profile
    } else if sets(shared_shell) {
        LayoutPreferenceSource::Global
    } else {
        LayoutPreferenceSource::Layout
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(id: &str, role: Option<ShellRole>, anchor: &'static str) -> LayoutRoot {
        LayoutRoot {
            id: id.into(),
            role,
            anchor: Some(anchor),
            pinned: false,
        }
    }

    fn anchors(roots: &[LayoutRoot]) -> Vec<Option<&'static str>> {
        roots.iter().map(|root| root.anchor).collect()
    }

    fn prefer(side: DockSide) -> LayoutSettings {
        LayoutSettings {
            dock_side: side,
            ..LayoutSettings::default()
        }
    }

    fn rail_layout() -> Vec<LayoutRoot> {
        vec![
            root("rail", Some(ShellRole::Dock), "left"),
            root("notes", Some(ShellRole::Notifications), "right"),
            root("bar", Some(ShellRole::Panel), "top"),
            LayoutRoot {
                id: "settings".into(),
                role: None,
                anchor: None,
                pinned: false,
            },
        ]
    }

    #[test]
    fn banner_position_places_only_unpinned_notification_layers_after_mirroring() {
        let mut roots = rail_layout();
        roots[3].role = Some(ShellRole::Notifications);
        let mut pinned = root("pinned", Some(ShellRole::Notifications), "top-right");
        pinned.pinned = true;
        roots.push(pinned);
        let settings = LayoutSettings {
            dock_side: DockSide::Right,
            banner_position: BannerPosition::BottomRight,
        };
        let (placed, diagnostics) = apply_layout_preferences(roots, &settings);
        assert!(diagnostics.is_empty());
        assert_eq!(
            anchors(&placed),
            [Some("right"), Some("bottom-right"), Some("top"), None, Some("top-right")]
        );
    }

    #[test]
    fn a_side_dock_on_the_other_side_mirrors_every_side_anchor() {
        let (roots, diagnostics) = apply_layout_preferences(rail_layout(), &prefer(DockSide::Right));
        assert_eq!(
            anchors(&roots),
            [Some("right"), Some("left"), Some("top"), None]
        );
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn a_dock_already_on_the_preferred_side_and_as_designed_change_nothing() {
        for side in [DockSide::Left, DockSide::Layout] {
            let (roots, diagnostics) = apply_layout_preferences(rail_layout(), &prefer(side));
            assert_eq!(roots, rail_layout());
            assert!(diagnostics.is_empty());
        }
    }

    #[test]
    fn top_docks_and_layouts_without_a_dock_are_untouched() {
        let top = vec![
            root("dock", Some(ShellRole::Dock), "bottom"),
            root("notes", Some(ShellRole::Notifications), "right"),
        ];
        assert_eq!(
            apply_layout_preferences(top.clone(), &prefer(DockSide::Left)).0,
            top
        );
        let no_dock = vec![
            root("rail", Some(ShellRole::Panel), "left"),
            root("notes", None, "right"),
        ];
        assert_eq!(
            apply_layout_preferences(no_dock.clone(), &prefer(DockSide::Right)).0,
            no_dock
        );
    }

    #[test]
    fn docks_on_both_sides_are_ambiguous() {
        let both = vec![
            root("rail", Some(ShellRole::Dock), "left"),
            root("shelf", Some(ShellRole::Dock), "right"),
        ];
        let (roots, diagnostics) = apply_layout_preferences(both.clone(), &prefer(DockSide::Left));
        assert_eq!(roots, both);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, "dock_side_ambiguous");
        assert!(diagnostics[0].message.contains("rail, shelf"));
    }

    #[test]
    fn a_root_the_user_placed_keeps_its_anchor() {
        let mut layout = rail_layout();
        layout[1].pinned = true;
        let (roots, _) = apply_layout_preferences(layout, &prefer(DockSide::Right));
        assert_eq!(
            anchors(&roots),
            [Some("right"), Some("right"), Some("top"), None]
        );
    }

    #[test]
    fn the_profile_layer_outranks_the_global_default() {
        let global = serde_json::json!({ "layout": { "dock_side": "left" } });
        let profile = serde_json::json!({ "layout": { "dock_side": "layout" } });
        let other = serde_json::json!({ "theme": {} });
        let none = serde_json::json!({});
        assert_eq!(
            dock_side_source(&global, Some(&profile)),
            LayoutPreferenceSource::Profile
        );
        assert_eq!(
            dock_side_source(&global, Some(&other)),
            LayoutPreferenceSource::Global
        );
        assert_eq!(dock_side_source(&global, None), LayoutPreferenceSource::Global);
        assert_eq!(dock_side_source(&none, Some(&other)), LayoutPreferenceSource::Layout);
    }
}
