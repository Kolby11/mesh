//! Which outputs a root surface is shown on (spec 01 §3.3, "Outputs").
//!
//! Pure policy: the shell feeds it the compositor's outputs and the user's
//! `shell.outputs` settings, and instantiates one surface per returned output.

use crate::SurfacePolicyEdge;
use serde::{Deserialize, Serialize};

/// One output in logical (compositor) coordinates.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OutputGeometry {
    /// The connector name (`DP-1`, `eDP-2`), stable across reconnects.
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl OutputGeometry {
    pub fn new(name: impl Into<String>, x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            name: name.into(),
            x,
            y,
            width,
            height,
        }
    }

    fn left(&self) -> i64 {
        i64::from(self.x)
    }

    fn top(&self) -> i64 {
        i64::from(self.y)
    }

    fn right(&self) -> i64 {
        i64::from(self.x) + i64::from(self.width)
    }

    fn bottom(&self) -> i64 {
        i64::from(self.y) + i64::from(self.height)
    }

    /// Twice the centre, so odd sizes stay integral.
    fn doubled_centre(&self) -> (i64, i64) {
        (self.left() + self.right(), self.top() + self.bottom())
    }

    fn contains_origin(&self) -> bool {
        self.left() <= 0 && 0 < self.right() && self.top() <= 0 && 0 < self.bottom()
    }

    /// The usable logical extent of this output after subtracting reserved
    /// edge insets.
    pub fn work_area(&self, insets: SafeAreaInsets) -> (u32, u32) {
        (
            self.width
                .saturating_sub(insets.left.saturating_add(insets.right)),
            self.height
                .saturating_sub(insets.top.saturating_add(insets.bottom)),
        )
    }
}

/// Reserved logical pixels along each edge of an output (e.g. from docked bars
/// and side rails with positive exclusive zones).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SafeAreaInsets {
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
    pub left: u32,
}

/// One layer surface's exclusive-zone contribution on an output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExclusiveSurface<'a> {
    pub output: &'a str,
    pub edge: SurfacePolicyEdge,
    pub exclusive_zone: i32,
    pub visible: bool,
}

fn clamp_inset_pair(first: u32, second: u32, axis_extent: u32) -> (u32, u32) {
    let limit = axis_extent.saturating_sub(1);
    let total = u64::from(first) + u64::from(second);
    if total <= u64::from(limit) {
        return (first, second);
    }
    if limit == 0 {
        return (0, 0);
    }
    let scaled_first = ((u128::from(first) * u128::from(limit)) / u128::from(total)) as u32;
    let scaled_second = ((u128::from(second) * u128::from(limit)) / u128::from(total)) as u32;
    (scaled_first, scaled_second)
}

/// Compute per-output safe-area insets from the visible surfaces with positive
/// exclusive zones bound to `output.name`, clamping opposing pairs so the
/// resulting work area stays strictly positive on non-empty outputs.
pub fn compute_safe_area_insets(
    output: &OutputGeometry,
    surfaces: &[ExclusiveSurface<'_>],
) -> SafeAreaInsets {
    let mut top = 0u32;
    let mut right = 0u32;
    let mut bottom = 0u32;
    let mut left = 0u32;

    for surface in surfaces {
        if !surface.visible || surface.output != output.name || surface.exclusive_zone <= 0 {
            continue;
        }
        let zone = surface.exclusive_zone as u32;
        match surface.edge {
            SurfacePolicyEdge::Top => top = top.saturating_add(zone),
            SurfacePolicyEdge::Right => right = right.saturating_add(zone),
            SurfacePolicyEdge::Bottom => bottom = bottom.saturating_add(zone),
            SurfacePolicyEdge::Left => left = left.saturating_add(zone),
            SurfacePolicyEdge::TopLeft
            | SurfacePolicyEdge::TopRight
            | SurfacePolicyEdge::BottomLeft
            | SurfacePolicyEdge::BottomRight => {}
        }
    }

    let (left, right) = clamp_inset_pair(left, right, output.width);
    let (top, bottom) = clamp_inset_pair(top, bottom, output.height);
    SafeAreaInsets {
        top,
        right,
        bottom,
        left,
    }
}

/// `shell.outputs.mode`: how a profile spreads its roots over the outputs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum OutputMode {
    /// Each edge root on the output owning that edge of the desktop.
    #[default]
    Split,
    /// Roots only on the primary output.
    Primary,
    /// Every root on every output.
    Every,
}

impl OutputMode {
    pub const VALUES: &'static [&'static str] = &["split", "primary", "every"];

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "split" => Some(Self::Split),
            "primary" => Some(Self::Primary),
            "every" => Some(Self::Every),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Split => "split",
            Self::Primary => "primary",
            Self::Every => "every",
        }
    }
}

/// A root's `surface.output`: follow the mode, or pin the root.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum OutputOverride {
    #[default]
    Follow,
    Every,
    Primary,
    /// A connector name.
    Named(String),
}

impl OutputOverride {
    /// Any string is valid: a value other than the keywords names a
    /// connector. An empty value follows the mode.
    pub fn parse(value: &str) -> Self {
        match value.trim() {
            "" | "follow" => Self::Follow,
            "every" => Self::Every,
            "primary" => Self::Primary,
            name => Self::Named(name.to_string()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Follow => "follow",
            Self::Every => "every",
            Self::Primary => "primary",
            Self::Named(name) => name,
        }
    }
}

/// What kind of root is being placed. Decided from static placement, never
/// from measured geometry, so a CSS width change cannot move a surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputPlacementClass {
    /// A `background` layer surface (a wallpaper): every output.
    Background,
    /// Persistent chrome anchored to an edge (a layer surface visible on
    /// start).
    Edge(SurfacePolicyEdge),
    /// An on-demand layer surface (hidden on start): one instance on the
    /// output the user is working on, the primary when none is known.
    Floating,
    /// A session-lock UI surface: every connected output with the primary
    /// first, ignoring mode and user overrides so no output is left uncovered.
    Lock,
    /// Windows: the compositor places them.
    Unplaced,
}

/// The outputs a root is shown on. The first is the home placement, which
/// keeps the root's own instance; each further output gets its own instance.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutputPlacement {
    pub outputs: Vec<String>,
    /// The connector `surface.output` named when no such output is
    /// connected; placement then followed the mode.
    pub missing_output: Option<String>,
}

impl OutputPlacement {
    pub fn home(&self) -> Option<&str> {
        self.outputs.first().map(String::as_str)
    }

    pub fn extra_outputs(&self) -> &[String] {
        self.outputs.get(1..).unwrap_or_default()
    }

    /// The same outputs with `current` as the home when it is one of them.
    ///
    /// A root shown on several outputs keeps its own instance where it
    /// already is: taking the resolved home instead would recreate that
    /// instance's surface there and mount a fresh one on the output it left.
    pub fn keeping_home(mut self, current: Option<&str>) -> Self {
        if let Some(index) =
            current.and_then(|current| self.outputs.iter().position(|output| output == current))
        {
            self.outputs[..=index].rotate_right(1);
        }
        self
    }
}

/// The primary output: the configured connector when connected, else the
/// output containing the desktop origin, else the first in compositor order.
/// `None` only when there are no outputs.
pub fn primary_output(outputs: &[OutputGeometry], configured: Option<&str>) -> Option<usize> {
    if outputs.is_empty() {
        return None;
    }
    configured
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .and_then(|name| outputs.iter().position(|output| output.name == name))
        .or_else(|| outputs.iter().position(OutputGeometry::contains_origin))
        .or(Some(0))
}

/// The output that owns `edge` of the combined desktop: the topmost for a top
/// edge, and so on. Ties go to `primary` when it is among them, else to the
/// tied output whose centre is nearest the primary's, then compositor order.
pub fn edge_output(
    outputs: &[OutputGeometry],
    edge: SurfacePolicyEdge,
    primary: usize,
) -> Option<usize> {
    let extent = |output: &OutputGeometry| match edge {
        SurfacePolicyEdge::Top | SurfacePolicyEdge::TopLeft | SurfacePolicyEdge::TopRight => -output.top(),
        SurfacePolicyEdge::Bottom | SurfacePolicyEdge::BottomLeft | SurfacePolicyEdge::BottomRight => output.bottom(),
        SurfacePolicyEdge::Left => -output.left(),
        SurfacePolicyEdge::Right => output.right(),
    };
    let extreme = outputs.iter().map(extent).max()?;
    let tied = || {
        outputs
            .iter()
            .enumerate()
            .filter(move |(_, output)| extent(output) == extreme)
    };
    if tied().any(|(index, _)| index == primary) {
        return Some(primary);
    }
    let (px, py) = outputs.get(primary)?.doubled_centre();
    tied()
        .min_by_key(|(index, output)| {
            let (x, y) = output.doubled_centre();
            let (dx, dy) = (i128::from(x - px), i128::from(y - py));
            (dx * dx + dy * dy, *index)
        })
        .map(|(index, _)| index)
}

/// Resolve the outputs one root is shown on. An empty output list (no
/// compositor geometry yet, or a backend without outputs) leaves every
/// surface to the compositor.
///
/// `active` is the connector the user is working on (where the pointer or
/// keyboard focus last was). An on-demand (`Floating`) root that follows the
/// mode opens on it in every mode, falling back to the primary when it is
/// unknown or no longer connected; `every` and a pinned output still win.
pub fn resolve_output_placement(
    outputs: &[OutputGeometry],
    configured_primary: Option<&str>,
    active: Option<&str>,
    mode: OutputMode,
    class: OutputPlacementClass,
    output: &OutputOverride,
) -> OutputPlacement {
    let Some(primary) = primary_output(outputs, configured_primary) else {
        return OutputPlacement::default();
    };
    if class == OutputPlacementClass::Unplaced {
        return OutputPlacement::default();
    }
    let everywhere = |home: usize| {
        std::iter::once(home)
            .chain((0..outputs.len()).filter(move |index| *index != home))
            .map(|index| outputs[index].name.clone())
            .collect::<Vec<_>>()
    };
    if class == OutputPlacementClass::Lock {
        return OutputPlacement {
            outputs: everywhere(primary),
            missing_output: None,
        };
    }
    // Where the root sits in `split`; also the home placement when it is
    // shown everywhere, so changing the mode does not move its own instance.
    let active_index = active
        .map(str::trim)
        .and_then(|name| outputs.iter().position(|output| output.name == name));
    let split_home = match class {
        OutputPlacementClass::Edge(edge) => edge_output(outputs, edge, primary).unwrap_or(primary),
        OutputPlacementClass::Floating => active_index.unwrap_or(primary),
        _ => primary,
    };
    let follow = || match (class, mode) {
        (OutputPlacementClass::Floating, _) => vec![outputs[split_home].name.clone()],
        (OutputPlacementClass::Background, _) | (_, OutputMode::Every) => everywhere(split_home),
        (_, OutputMode::Primary) => vec![outputs[primary].name.clone()],
        (_, OutputMode::Split) => vec![outputs[split_home].name.clone()],
    };
    match output {
        OutputOverride::Follow => OutputPlacement {
            outputs: follow(),
            missing_output: None,
        },
        OutputOverride::Every => OutputPlacement {
            outputs: everywhere(split_home),
            missing_output: None,
        },
        OutputOverride::Primary => OutputPlacement {
            outputs: vec![outputs[primary].name.clone()],
            missing_output: None,
        },
        OutputOverride::Named(name) => match outputs.iter().find(|output| output.name == *name) {
            Some(found) => OutputPlacement {
                outputs: vec![found.name.clone()],
                missing_output: None,
            },
            None => OutputPlacement {
                outputs: follow(),
                missing_output: Some(name.clone()),
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use OutputPlacementClass::{Background, Edge, Floating, Lock, Unplaced};
    use SurfacePolicyEdge::{Bottom, Left, Right, Top};

    /// The owner's desk: two 4K monitors side by side sharing a top edge,
    /// the laptop panel below the left one.
    fn owner_layout() -> Vec<OutputGeometry> {
        vec![
            OutputGeometry::new("DP-1", 6580, -373, 3840, 2160),
            OutputGeometry::new("DP-2", 10420, -373, 3840, 2160),
            OutputGeometry::new("eDP-2", 7108, 1865, 2880, 1800),
        ]
    }

    fn laptop_first() -> Vec<OutputGeometry> {
        let mut outputs = owner_layout();
        outputs.rotate_right(1);
        outputs
    }

    fn place(
        outputs: &[OutputGeometry],
        primary: Option<&str>,
        mode: OutputMode,
        class: OutputPlacementClass,
    ) -> Vec<String> {
        resolve_output_placement(outputs, primary, None, mode, class, &OutputOverride::Follow)
            .outputs
    }

    fn names(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn primary_prefers_the_setting_then_the_origin_then_the_first_output() {
        let outputs = owner_layout();
        assert_eq!(primary_output(&outputs, Some("DP-2")), Some(1));
        assert_eq!(primary_output(&outputs, Some(" eDP-2 ")), Some(2));
        // Disconnected or unset, and no output holds the origin.
        assert_eq!(primary_output(&outputs, Some("HDMI-A-1")), Some(0));
        assert_eq!(primary_output(&outputs, None), Some(0));
        assert_eq!(primary_output(&laptop_first(), None), Some(0));
        let origin = vec![
            OutputGeometry::new("DP-3", -1920, 0, 1920, 1080),
            OutputGeometry::new("DP-4", 0, 0, 2560, 1440),
        ];
        assert_eq!(primary_output(&origin, None), Some(1));
        assert_eq!(primary_output(&origin, Some("")), Some(1));
        assert_eq!(primary_output(&[], Some("DP-1")), None);
    }

    #[test]
    fn split_sends_each_edge_to_the_output_owning_it() {
        let outputs = owner_layout();
        let split = |class| place(&outputs, Some("DP-1"), OutputMode::Split, class);
        assert_eq!(split(Edge(Top)), names(&["DP-1"]));
        assert_eq!(split(Edge(Bottom)), names(&["eDP-2"]));
        assert_eq!(split(Edge(Right)), names(&["DP-2"]));
        assert_eq!(split(Edge(Left)), names(&["DP-1"]));
        assert_eq!(split(Floating), names(&["DP-1"]));
    }

    #[test]
    fn a_tie_goes_to_the_primary_when_it_is_tied() {
        let outputs = owner_layout();
        assert_eq!(
            place(&outputs, Some("DP-2"), OutputMode::Split, Edge(Top)),
            names(&["DP-2"])
        );
        assert_eq!(
            place(&outputs, Some("DP-1"), OutputMode::Split, Edge(Top)),
            names(&["DP-1"])
        );
    }

    #[test]
    fn a_tie_without_the_primary_goes_to_the_nearest_tied_output() {
        // The laptop is primary but sits below the tie: DP-1's centre is
        // nearer to it than DP-2's.
        for outputs in [owner_layout(), laptop_first()] {
            assert_eq!(
                place(&outputs, Some("eDP-2"), OutputMode::Split, Edge(Top)),
                names(&["DP-1"])
            );
            assert_eq!(
                place(&outputs, Some("eDP-2"), OutputMode::Split, Floating),
                names(&["eDP-2"])
            );
        }
        // Unset primary with the laptop first in compositor order behaves
        // the same, since no output holds the origin.
        assert_eq!(
            place(&laptop_first(), None, OutputMode::Split, Edge(Top)),
            names(&["DP-1"])
        );
    }

    #[test]
    fn an_equidistant_tie_falls_back_to_compositor_order() {
        let outputs = vec![
            OutputGeometry::new("A", 0, 0, 1000, 500),
            OutputGeometry::new("B", 1000, 0, 1000, 500),
            OutputGeometry::new("C", 500, 500, 1000, 500),
        ];
        // C's centre (1000, 750) is 500 px from both A's and B's in x.
        assert_eq!(
            place(&outputs, Some("C"), OutputMode::Split, Edge(Top)),
            names(&["A"])
        );
    }

    #[test]
    fn a_single_output_takes_everything() {
        let outputs = vec![OutputGeometry::new("eDP-1", 0, 0, 2880, 1800)];
        for mode in [OutputMode::Split, OutputMode::Primary, OutputMode::Every] {
            for class in [Background, Edge(Top), Edge(Left), Floating] {
                assert_eq!(place(&outputs, None, mode, class), names(&["eDP-1"]));
            }
        }
    }

    #[test]
    fn the_wallpaper_is_on_every_output_in_every_mode() {
        let outputs = owner_layout();
        for mode in [OutputMode::Split, OutputMode::Primary, OutputMode::Every] {
            assert_eq!(
                place(&outputs, Some("DP-2"), mode, Background),
                names(&["DP-2", "DP-1", "eDP-2"])
            );
        }
    }

    #[test]
    fn primary_mode_keeps_roots_on_the_primary() {
        let outputs = owner_layout();
        for class in [Edge(Top), Edge(Bottom), Edge(Right), Floating] {
            assert_eq!(
                place(&outputs, Some("eDP-2"), OutputMode::Primary, class),
                names(&["eDP-2"])
            );
        }
    }

    #[test]
    fn every_mode_keeps_the_split_home_first() {
        let outputs = owner_layout();
        assert_eq!(
            place(&outputs, Some("DP-1"), OutputMode::Every, Edge(Bottom)),
            names(&["eDP-2", "DP-1", "DP-2"])
        );
        assert_eq!(
            resolve_output_placement(
                &outputs,
                Some("DP-2"),
                None,
                OutputMode::Primary,
                Floating,
                &OutputOverride::Every
            )
            .outputs,
            names(&["DP-2", "DP-1", "eDP-2"])
        );
    }

    #[test]
    fn windows_and_lock_surfaces_are_left_to_the_compositor() {
        let outputs = owner_layout();
        for mode in [OutputMode::Split, OutputMode::Primary, OutputMode::Every] {
            assert!(place(&outputs, None, mode, Unplaced).is_empty());
        }
    }

    #[test]
    fn no_outputs_places_nothing() {
        for class in [Background, Edge(Top), Floating] {
            assert_eq!(
                resolve_output_placement(
                    &[],
                    None,
                    None,
                    OutputMode::Every,
                    class,
                    &OutputOverride::Every
                ),
                OutputPlacement::default()
            );
        }
    }

    #[test]
    fn overrides_pin_a_root_whatever_the_mode() {
        let outputs = owner_layout();
        let resolve = |mode, output: &str| {
            resolve_output_placement(
                &outputs,
                Some("DP-1"),
                None,
                mode,
                Edge(Top),
                &OutputOverride::parse(output),
            )
        };
        assert_eq!(resolve(OutputMode::Split, "eDP-2").outputs, names(&["eDP-2"]));
        assert_eq!(resolve(OutputMode::Every, "DP-2").outputs, names(&["DP-2"]));
        assert_eq!(resolve(OutputMode::Every, "primary").outputs, names(&["DP-1"]));
        assert_eq!(
            resolve(OutputMode::Primary, "every").outputs,
            names(&["DP-1", "DP-2", "eDP-2"])
        );
        assert_eq!(resolve(OutputMode::Primary, "follow").outputs, names(&["DP-1"]));
        // A pinned wallpaper stays on its one output.
        assert_eq!(
            resolve_output_placement(
                &outputs,
                None,
                None,
                OutputMode::Split,
                Background,
                &OutputOverride::Named("DP-2".into()),
            )
            .outputs,
            names(&["DP-2"])
        );
    }

    #[test]
    fn a_missing_connector_follows_the_mode_and_is_reported() {
        let outputs = owner_layout();
        let placement = resolve_output_placement(
            &outputs,
            Some("DP-1"),
            None,
            OutputMode::Split,
            Edge(Bottom),
            &OutputOverride::parse("HDMI-A-1"),
        );
        assert_eq!(placement.outputs, names(&["eDP-2"]));
        assert_eq!(placement.missing_output.as_deref(), Some("HDMI-A-1"));
        assert_eq!(placement.home(), Some("eDP-2"));
        assert!(placement.extra_outputs().is_empty());
    }

    #[test]
    fn keywords_round_trip() {
        for value in OutputMode::VALUES {
            assert_eq!(OutputMode::parse(value).unwrap().as_str(), *value);
        }
        assert_eq!(OutputMode::parse("all"), None);
        for value in ["follow", "every", "primary", "DP-1"] {
            assert_eq!(OutputOverride::parse(value).as_str(), value);
        }
        assert_eq!(OutputOverride::parse(""), OutputOverride::Follow);
    }

    fn place_active(
        outputs: &[OutputGeometry],
        active: Option<&str>,
        mode: OutputMode,
        class: OutputPlacementClass,
        output: &OutputOverride,
    ) -> Vec<String> {
        resolve_output_placement(outputs, Some("DP-1"), active, mode, class, output).outputs
    }

    #[test]
    fn an_on_demand_root_opens_once_on_the_active_output_in_every_mode() {
        let outputs = owner_layout();
        for mode in [OutputMode::Split, OutputMode::Primary, OutputMode::Every] {
            assert_eq!(
                place_active(&outputs, Some("DP-2"), mode, Floating, &OutputOverride::Follow),
                names(&["DP-2"])
            );
        }
    }

    #[test]
    fn an_on_demand_root_falls_back_to_the_primary() {
        let outputs = owner_layout();
        for mode in [OutputMode::Split, OutputMode::Primary, OutputMode::Every] {
            for active in [None, Some("HDMI-A-1"), Some("")] {
                assert_eq!(
                    place_active(&outputs, active, mode, Floating, &OutputOverride::Follow),
                    names(&["DP-1"])
                );
            }
        }
    }

    #[test]
    fn overrides_beat_the_active_output() {
        let outputs = owner_layout();
        let on = |output: &str| {
            place_active(
                &outputs,
                Some("eDP-2"),
                OutputMode::Split,
                Floating,
                &OutputOverride::parse(output),
            )
        };
        assert_eq!(on("DP-2"), names(&["DP-2"]));
        assert_eq!(on("primary"), names(&["DP-1"]));
        assert_eq!(on("every"), names(&["eDP-2", "DP-1", "DP-2"]));
        // A missing connector follows the mode, so the active output.
        assert_eq!(on("HDMI-A-1"), names(&["eDP-2"]));
    }

    #[test]
    fn keeping_home_moves_only_a_listed_output_to_the_front() {
        let everywhere = OutputPlacement {
            outputs: names(&["DP-1", "DP-2", "eDP-2"]),
            missing_output: None,
        };
        assert_eq!(
            everywhere.clone().keeping_home(Some("eDP-2")).outputs,
            names(&["eDP-2", "DP-1", "DP-2"])
        );
        for current in [None, Some("DP-1"), Some("HDMI-A-1")] {
            assert_eq!(everywhere.clone().keeping_home(current), everywhere);
        }
        // One output is a move, not a choice of home.
        let single = OutputPlacement {
            outputs: names(&["DP-2"]),
            missing_output: Some("HDMI-A-1".into()),
        };
        assert_eq!(single.clone().keeping_home(Some("DP-1")), single);
        assert_eq!(
            OutputPlacement::default().keeping_home(Some("DP-1")),
            OutputPlacement::default()
        );
    }

    #[test]
    fn the_active_output_moves_only_on_demand_roots() {
        let outputs = owner_layout();
        for class in [Background, Edge(Top), Edge(Bottom)] {
            assert_eq!(
                place_active(&outputs, Some("DP-2"), OutputMode::Split, class, &OutputOverride::Follow),
                place(&outputs, Some("DP-1"), OutputMode::Split, class)
            );
        }
    }

    #[test]
    fn lock_covers_every_connected_output_with_primary_first_regardless_of_mode_or_override() {
        let outputs = owner_layout();
        for mode in [OutputMode::Split, OutputMode::Primary, OutputMode::Every] {
            for override_val in [
                OutputOverride::Follow,
                OutputOverride::Primary,
                OutputOverride::Every,
                OutputOverride::Named("DP-1".into()),
                OutputOverride::Named("HDMI-A-1".into()),
            ] {
                let placement = resolve_output_placement(
                    &outputs,
                    Some("DP-2"),
                    Some("eDP-2"),
                    mode,
                    Lock,
                    &override_val,
                );
                assert_eq!(placement.outputs, names(&["DP-2", "DP-1", "eDP-2"]));
                assert_eq!(placement.missing_output, None);
            }
        }
        assert_eq!(
            resolve_output_placement(
                &[],
                Some("DP-2"),
                None,
                OutputMode::Every,
                Lock,
                &OutputOverride::Every,
            ),
            OutputPlacement::default()
        );
    }

    #[test]
    fn safe_area_insets_sum_visible_positive_zones_per_output() {
        let dp1 = OutputGeometry::new("DP-1", 0, 0, 1920, 1080);
        let dp2 = OutputGeometry::new("DP-2", 1920, 0, 1024, 720);
        let surfaces = [
            ExclusiveSurface {
                output: "DP-1",
                edge: Top,
                exclusive_zone: 40,
                visible: true,
            },
            ExclusiveSurface {
                output: "DP-1",
                edge: Top,
                exclusive_zone: 16,
                visible: true,
            },
            ExclusiveSurface {
                output: "DP-1",
                edge: Bottom,
                exclusive_zone: 64,
                visible: true,
            },
            ExclusiveSurface {
                output: "DP-1",
                edge: Left,
                exclusive_zone: 72,
                visible: true,
            },
            ExclusiveSurface {
                output: "DP-1",
                edge: Right,
                exclusive_zone: 24,
                visible: true,
            },
            // Ignored: hidden, non-positive, or on a different output.
            ExclusiveSurface {
                output: "DP-1",
                edge: Top,
                exclusive_zone: 100,
                visible: false,
            },
            ExclusiveSurface {
                output: "DP-1",
                edge: Bottom,
                exclusive_zone: 0,
                visible: true,
            },
            ExclusiveSurface {
                output: "DP-1",
                edge: Left,
                exclusive_zone: -1,
                visible: true,
            },
            ExclusiveSurface {
                output: "DP-2",
                edge: Left,
                exclusive_zone: 80,
                visible: true,
            },
        ];

        let dp1_insets = compute_safe_area_insets(&dp1, &surfaces);
        assert_eq!(
            dp1_insets,
            SafeAreaInsets {
                top: 56,
                right: 24,
                bottom: 64,
                left: 72,
            }
        );
        assert_eq!(dp1.work_area(dp1_insets), (1920 - 96, 1080 - 120));

        let dp2_insets = compute_safe_area_insets(&dp2, &surfaces);
        assert_eq!(
            dp2_insets,
            SafeAreaInsets {
                top: 0,
                right: 0,
                bottom: 0,
                left: 80,
            }
        );
        assert_eq!(dp2.work_area(dp2_insets), (944, 720));
    }

    #[test]
    fn safe_area_insets_clamp_extreme_zones_below_output_dimensions() {
        let narrow = OutputGeometry::new("DP-1", 0, 0, 100, 50);
        let surfaces = [
            ExclusiveSurface {
                output: "DP-1",
                edge: Left,
                exclusive_zone: 80,
                visible: true,
            },
            ExclusiveSurface {
                output: "DP-1",
                edge: Right,
                exclusive_zone: 80,
                visible: true,
            },
            ExclusiveSurface {
                output: "DP-1",
                edge: Top,
                exclusive_zone: 500,
                visible: true,
            },
        ];
        let insets = compute_safe_area_insets(&narrow, &surfaces);
        assert!(insets.left + insets.right < narrow.width);
        assert!(insets.top + insets.bottom < narrow.height);
        assert_eq!(insets.left, insets.right);
        assert_eq!(insets.top, 49);
        assert_eq!(insets.bottom, 0);
        let work = narrow.work_area(insets);
        assert!(work.0 >= 1 && work.1 >= 1);

        let empty = OutputGeometry::new("DP-1", 0, 0, 0, 1);
        let empty_insets = compute_safe_area_insets(&empty, &surfaces);
        assert_eq!(empty_insets, SafeAreaInsets::default());
        assert_eq!(empty.work_area(empty_insets), (0, 1));

        // Arbitrary oversized insets passed directly to work_area never underflow.
        assert_eq!(
            narrow.work_area(SafeAreaInsets {
                top: u32::MAX,
                right: u32::MAX,
                bottom: u32::MAX,
                left: u32::MAX,
            }),
            (0, 0)
        );
    }
}
