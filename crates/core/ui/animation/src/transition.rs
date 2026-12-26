//! Transition controller and shared transition-safe style snapshots.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use mesh_core_elements::{
    BoxShadow, Corners, Dimension, Edges, NodeId, TextShadow, TransitionProperties,
    TransitionStyle, VisualFilter, WidgetNode,
    style::{BorderColors, Color, ColorInterpolation, ComputedStyle, Visibility},
};

use super::easing::{Easing, apply_easing, step_count};
use super::instance::{AnimationLifecycle, AnimationStep, NextChange};
use super::interpolate::Interpolate;
use super::policy::MotionPolicy;

/// Bundle of every property that can be transitioned or keyframed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimatableStyle {
    /// Width measured for this authored style by the layout pass.
    pub used_width: f32,
    /// Height measured for this authored style by the layout pass.
    pub used_height: f32,
    /// Content-box dimensions used to resolve percentage constraints.
    pub containing_block: Option<(f32, f32)>,
    pub border_radius: Corners,
    pub border_width: Edges,
    pub opacity: f32,
    pub background_color: Color,
    pub border_color: BorderColors,
    pub color: Color,
    pub icon_fill: Option<f32>,
    pub icon_weight: Option<f32>,
    pub icon_grade: Option<f32>,
    pub icon_optical_size: Option<f32>,
    pub width: Dimension,
    pub height: Dimension,
    pub min_width: Dimension,
    pub max_width: Dimension,
    pub min_height: Dimension,
    pub max_height: Dimension,
    pub padding: Edges,
    pub margin: Edges,
    pub transform: mesh_core_elements::Transform2D,
    pub box_shadow: BoxShadow,
    /// The first `box-shadow` layer is colored `currentColor`.
    pub box_shadow_follows_color: bool,
    /// The first `text-shadow` layer; later layers do not interpolate.
    pub text_shadow: TextShadow,
    pub filter: VisualFilter,
    pub backdrop_filter: VisualFilter,
    pub font_size: f32,
    pub letter_spacing: f32,
    pub line_height: f32,
    pub gap: f32,
    pub row_gap: Option<f32>,
    pub column_gap: Option<f32>,
    pub inset_top: Option<f32>,
    pub inset_right: Option<f32>,
    pub inset_bottom: Option<f32>,
    pub inset_left: Option<f32>,
    pub visibility: Visibility,
    /// How colors mix; the style being moved toward decides.
    pub color_interpolation: ColorInterpolation,
}

impl AnimatableStyle {
    pub fn from_node(node: &WidgetNode) -> Self {
        Self::from_style_and_layout(&node.computed_style, node.layout)
    }

    /// Capture the displayed style and used box from an immutable frame record.
    pub fn from_style_and_layout(
        s: &ComputedStyle,
        layout: mesh_core_elements::LayoutRect,
    ) -> Self {
        Self {
            used_width: layout.width,
            used_height: layout.height,
            containing_block: None,
            // Clamp to the radius the painter can actually draw for this box so
            // transitions and keyframes interpolate toward the visible value
            // rather than an over-large authored radius.
            border_radius: visual_border_radius(s.border_radius, layout.width, layout.height),
            border_width: s.border_width,
            opacity: s.opacity,
            background_color: s.background_color,
            border_color: s.border_color,
            color: s.color,
            icon_fill: s.icon_fill,
            icon_weight: s.icon_weight,
            icon_grade: s.icon_grade,
            icon_optical_size: s.icon_optical_size,
            width: s.width,
            height: s.height,
            min_width: s.min_width,
            max_width: s.max_width,
            min_height: s.min_height,
            max_height: s.max_height,
            padding: s.padding,
            margin: s.margin,
            transform: s.transform,
            box_shadow: s.box_shadow,
            box_shadow_follows_color: s.current_color.box_shadows & 1 != 0,
            text_shadow: s.text_shadows.first().copied().unwrap_or(TextShadow::NONE),
            filter: s.filter,
            backdrop_filter: s.backdrop_filter,
            font_size: s.font_size,
            letter_spacing: s.letter_spacing,
            line_height: s.line_height,
            gap: s.gap,
            row_gap: s.row_gap,
            column_gap: s.column_gap,
            inset_top: s.inset_top,
            inset_right: s.inset_right,
            inset_bottom: s.inset_bottom,
            inset_left: s.inset_left,
            visibility: s.visibility,
            color_interpolation: s.color_interpolation,
        }
    }

    pub fn from_node_in_containing_block(node: &WidgetNode, containing_block: (f32, f32)) -> Self {
        Self {
            containing_block: Some(containing_block),
            ..Self::from_node(node)
        }
    }

    fn resolved_lengths(mut self) -> Self {
        let resolve = |value: Dimension, used: f32, reference: Option<f32>| match value {
            Dimension::Px(value) => Dimension::Px(value),
            Dimension::Percent(percent) => {
                Dimension::Px(reference.map_or(used, |basis| basis * percent / 100.0))
            }
            _ => Dimension::Px(used),
        };
        self.width = resolve(self.width, self.used_width, None);
        self.height = resolve(self.height, self.used_height, None);
        for dimension in [&mut self.min_width, &mut self.max_width] {
            *dimension = resolve(
                *dimension,
                self.used_width,
                self.containing_block.map(|size| size.0),
            );
        }
        for dimension in [&mut self.min_height, &mut self.max_height] {
            *dimension = resolve(
                *dimension,
                self.used_height,
                self.containing_block.map(|size| size.1),
            );
        }
        self
    }

    /// Both endpoints with lengths in pixels, except a dimension that is a
    /// percentage at both ends: it interpolates as a percentage, so layout
    /// resolves it against its container on every frame.
    fn interpolation_pair(from: Self, to: Self) -> (Self, Self) {
        let (mut resolved_from, mut resolved_to) = (from.resolved_lengths(), to.resolved_lengths());
        macro_rules! keep_percentages {
            ($($field:ident),*) => {$(
                if matches!(
                    (from.$field, to.$field),
                    (Dimension::Percent(_), Dimension::Percent(_))
                ) {
                    resolved_from.$field = from.$field;
                    resolved_to.$field = to.$field;
                }
            )*};
        }
        keep_percentages!(width, height, min_width, max_width, min_height, max_height);
        (resolved_from, resolved_to)
    }

    pub fn apply_to_node(self, node: &mut WidgetNode) {
        let s = &mut node.computed_style;
        s.border_radius = self.border_radius;
        s.border_width = self.border_width;
        s.opacity = self.opacity;
        s.background_color = self.background_color;
        s.border_color = self.border_color;
        s.color = self.color;
        apply_first_text_shadow(s, self.text_shadow);
        s.icon_fill = self.icon_fill;
        s.icon_weight = self.icon_weight;
        s.icon_grade = self.icon_grade;
        s.icon_optical_size = self.icon_optical_size;
        s.width = self.width;
        s.height = self.height;
        s.min_width = self.min_width;
        s.max_width = self.max_width;
        s.min_height = self.min_height;
        s.max_height = self.max_height;
        s.padding = self.padding;
        s.margin = self.margin;
        s.transform = self.transform;
        s.box_shadow = self.box_shadow;
        s.current_color.box_shadows =
            (s.current_color.box_shadows & !1) | u64::from(self.box_shadow_follows_color);
        s.resolve_current_color();
        s.filter = self.filter;
        s.backdrop_filter = self.backdrop_filter;
        s.font_size = self.font_size;
        s.letter_spacing = self.letter_spacing;
        s.line_height = self.line_height;
        s.gap = self.gap;
        s.row_gap = self.row_gap;
        s.column_gap = self.column_gap;
        s.inset_top = self.inset_top;
        s.inset_right = self.inset_right;
        s.inset_bottom = self.inset_bottom;
        s.inset_left = self.inset_left;
        s.visibility = self.visibility;
    }

    /// Build the start-of-animation snapshot: take the previous displayed value
    /// for any property the transition opts into, and the desired (new) value
    /// for everything else. Only the opted-in properties differ between `from`
    /// and `to`, so the animator only ever interpolates those.
    pub fn selective_from(previous: Self, desired: Self, props: TransitionProperties) -> Self {
        Self {
            containing_block: previous.containing_block,
            used_width: pick(
                props.animates_width(),
                previous.used_width,
                desired.used_width,
            ),
            used_height: pick(
                props.animates_height(),
                previous.used_height,
                desired.used_height,
            ),
            border_radius: pick(
                props.animates_border_radius(),
                previous.border_radius,
                desired.border_radius,
            ),
            border_width: pick(
                props.animates_border_width(),
                previous.border_width,
                desired.border_width,
            ),
            opacity: pick(props.animates_opacity(), previous.opacity, desired.opacity),
            background_color: pick(
                props.animates_background_color(),
                previous.background_color,
                desired.background_color,
            ),
            border_color: pick(
                props.animates_border_color(),
                previous.border_color,
                desired.border_color,
            ),
            color: pick(props.animates_color(), previous.color, desired.color),
            icon_fill: pick(
                props.animates_icon_fill(),
                previous.icon_fill,
                desired.icon_fill,
            ),
            icon_weight: pick(
                props.animates_icon_weight(),
                previous.icon_weight,
                desired.icon_weight,
            ),
            icon_grade: pick(
                props.animates_icon_grade(),
                previous.icon_grade,
                desired.icon_grade,
            ),
            icon_optical_size: pick(
                props.animates_icon_optical_size(),
                previous.icon_optical_size,
                desired.icon_optical_size,
            ),
            width: pick(props.animates_width(), previous.width, desired.width),
            height: pick(props.animates_height(), previous.height, desired.height),
            min_width: pick(
                props.animates_min_width(),
                previous.min_width,
                desired.min_width,
            ),
            max_width: pick(
                props.animates_max_width(),
                previous.max_width,
                desired.max_width,
            ),
            min_height: pick(
                props.animates_min_height(),
                previous.min_height,
                desired.min_height,
            ),
            max_height: pick(
                props.animates_max_height(),
                previous.max_height,
                desired.max_height,
            ),
            padding: pick(props.animates_padding(), previous.padding, desired.padding),
            margin: pick(props.animates_margin(), previous.margin, desired.margin),
            transform: pick(
                props.animates_transform(),
                previous.transform,
                desired.transform,
            ),
            box_shadow: pick(
                props.animates_box_shadow(),
                previous.box_shadow,
                desired.box_shadow,
            ),
            box_shadow_follows_color: pick(
                props.animates_box_shadow(),
                previous.box_shadow_follows_color,
                desired.box_shadow_follows_color,
            ),
            text_shadow: pick(
                props.animates_text_shadow(),
                previous.text_shadow,
                desired.text_shadow,
            ),
            filter: pick(props.animates_filter(), previous.filter, desired.filter),
            backdrop_filter: pick(
                props.animates_backdrop_filter(),
                previous.backdrop_filter,
                desired.backdrop_filter,
            ),
            font_size: pick(
                props.animates_font_size(),
                previous.font_size,
                desired.font_size,
            ),
            letter_spacing: pick(
                props.animates_letter_spacing(),
                previous.letter_spacing,
                desired.letter_spacing,
            ),
            line_height: pick(
                props.animates_line_height(),
                previous.line_height,
                desired.line_height,
            ),
            gap: pick(props.animates_gap(), previous.gap, desired.gap),
            row_gap: pick(props.animates_gap(), previous.row_gap, desired.row_gap),
            column_gap: pick(props.animates_gap(), previous.column_gap, desired.column_gap),
            inset_top: pick(
                props.animates_inset_top(),
                previous.inset_top,
                desired.inset_top,
            ),
            inset_right: pick(
                props.animates_inset_right(),
                previous.inset_right,
                desired.inset_right,
            ),
            inset_bottom: pick(
                props.animates_inset_bottom(),
                previous.inset_bottom,
                desired.inset_bottom,
            ),
            inset_left: pick(
                props.animates_inset_left(),
                previous.inset_left,
                desired.inset_left,
            ),
            // Visibility is discrete, so the transition must start from the
            // value that was actually displayed. `lerp_visibility` keeps this
            // snapshot visible during an exit until the transition endpoint.
            visibility: previous.visibility,
            color_interpolation: desired.color_interpolation,
        }
    }

    /// Layer one entry's interpolated value onto a composed style: take the
    /// properties `props` opts into from `overlay` and everything else,
    /// including the discrete `visibility`, from `base`.
    ///
    /// Entries own disjoint property sets, so composing them in any order
    /// yields the same style. `visibility` belongs to no entry's set and is
    /// resolved separately by the caller.
    pub fn overlay(base: Self, overlay: Self, props: TransitionProperties) -> Self {
        let mut merged = Self::selective_from(overlay, base, props);
        merged.visibility = base.visibility;
        merged
    }

    /// True if any property the transition opts into differs between `self` and
    /// `other`. Used to decide whether a transition needs to (re)start.
    pub fn differs(&self, other: &Self, props: TransitionProperties) -> bool {
        (props.animates_border_radius() && self.border_radius != other.border_radius)
            || (props.animates_border_width() && self.border_width != other.border_width)
            || (props.animates_opacity() && self.opacity != other.opacity)
            || (props.animates_background_color()
                && self.background_color != other.background_color)
            || (props.animates_border_color() && self.border_color != other.border_color)
            || (props.animates_color() && self.color != other.color)
            || (props.animates_icon_fill() && self.icon_fill != other.icon_fill)
            || (props.animates_icon_weight() && self.icon_weight != other.icon_weight)
            || (props.animates_icon_grade() && self.icon_grade != other.icon_grade)
            || (props.animates_icon_optical_size()
                && self.icon_optical_size != other.icon_optical_size)
            || (props.animates_width() && self.width != other.width)
            || (props.animates_height() && self.height != other.height)
            || (props.animates_min_width() && self.min_width != other.min_width)
            || (props.animates_max_width() && self.max_width != other.max_width)
            || (props.animates_min_height() && self.min_height != other.min_height)
            || (props.animates_max_height() && self.max_height != other.max_height)
            || (props.animates_padding() && self.padding != other.padding)
            || (props.animates_margin() && self.margin != other.margin)
            || (props.animates_transform() && self.transform != other.transform)
            || (props.animates_box_shadow() && self.box_shadow != other.box_shadow)
            || (props.animates_text_shadow() && self.text_shadow != other.text_shadow)
            || (props.animates_filter() && self.filter != other.filter)
            || (props.animates_backdrop_filter() && self.backdrop_filter != other.backdrop_filter)
            || (props.animates_font_size() && self.font_size != other.font_size)
            || (props.animates_letter_spacing() && self.letter_spacing != other.letter_spacing)
            || (props.animates_line_height() && self.line_height != other.line_height)
            || (props.animates_gap() && (self.gap != other.gap || self.row_gap != other.row_gap || self.column_gap != other.column_gap))
            || (props.animates_inset_top() && self.inset_top != other.inset_top)
            || (props.animates_inset_right() && self.inset_right != other.inset_right)
            || (props.animates_inset_bottom() && self.inset_bottom != other.inset_bottom)
            || (props.animates_inset_left() && self.inset_left != other.inset_left)
    }
    /// The properties in `props` whose values differ between `self` and
    /// `other`.
    pub fn differing(&self, other: &Self, props: TransitionProperties) -> TransitionProperties {
        let props = props.intersection(TransitionProperties::all());
        macro_rules! differing {
            ($($field:ident),*) => {
                TransitionProperties {
                    all: false,
                    $($field: props.$field && self.$field != other.$field,)*
                }
            };
        }
        differing!(
            border_radius,
            border_width,
            opacity,
            background_color,
            border_color,
            color,
            icon_fill,
            icon_weight,
            icon_grade,
            icon_optical_size,
            width,
            height,
            min_width,
            max_width,
            min_height,
            max_height,
            padding,
            margin,
            transform,
            box_shadow,
            text_shadow,
            filter,
            backdrop_filter,
            font_size,
            letter_spacing,
            line_height,
            gap,
            inset_top,
            inset_right,
            inset_bottom,
            inset_left
        )
    }
}

/// The radii the painter renders for a box of this size: when two adjacent
/// radii exceed their shared side, all four scale down by the same factor
/// (CSS Backgrounds 3 §5.5). A single corner may span the whole side.
fn visual_border_radius(radius: Corners, width: f32, height: f32) -> Corners {
    if width <= 0.0 || height <= 0.0 {
        return radius;
    }
    let fit = |side: f32, a: f32, b: f32| if a + b > side { side / (a + b) } else { 1.0 };
    let scale = fit(width, radius.top_left, radius.top_right)
        .min(fit(width, radius.bottom_left, radius.bottom_right))
        .min(fit(height, radius.top_left, radius.bottom_left))
        .min(fit(height, radius.top_right, radius.bottom_right));
    Corners {
        top_left: radius.top_left * scale,
        top_right: radius.top_right * scale,
        bottom_right: radius.bottom_right * scale,
        bottom_left: radius.bottom_left * scale,
    }
}

fn pick<T>(use_previous: bool, previous: T, desired: T) -> T {
    if use_previous { previous } else { desired }
}

impl Interpolate for AnimatableStyle {
    fn lerp(self, other: Self, progress: f32) -> Self {
        let mix = |from: Color, to: Color| other.color_interpolation.mix(from, to, progress);
        Self {
            containing_block: other.containing_block,
            used_width: self.used_width.lerp(other.used_width, progress),
            used_height: self.used_height.lerp(other.used_height, progress),
            border_radius: self.border_radius.lerp(other.border_radius, progress),
            border_width: self.border_width.lerp(other.border_width, progress),
            opacity: self.opacity.lerp(other.opacity, progress),
            background_color: mix(self.background_color, other.background_color),
            border_color: BorderColors {
                top: mix(self.border_color.top, other.border_color.top),
                right: mix(self.border_color.right, other.border_color.right),
                bottom: mix(self.border_color.bottom, other.border_color.bottom),
                left: mix(self.border_color.left, other.border_color.left),
            },
            color: mix(self.color, other.color),
            icon_fill: lerp_icon_axis(self.icon_fill, other.icon_fill, progress),
            icon_weight: lerp_icon_axis(self.icon_weight, other.icon_weight, progress),
            icon_grade: lerp_icon_axis(self.icon_grade, other.icon_grade, progress),
            icon_optical_size: lerp_icon_axis(
                self.icon_optical_size,
                other.icon_optical_size,
                progress,
            ),
            width: lerp_dimension(self.width, other.width, progress),
            height: lerp_dimension(self.height, other.height, progress),
            min_width: lerp_dimension(self.min_width, other.min_width, progress),
            max_width: lerp_dimension(self.max_width, other.max_width, progress),
            min_height: lerp_dimension(self.min_height, other.min_height, progress),
            max_height: lerp_dimension(self.max_height, other.max_height, progress),
            padding: self.padding.lerp(other.padding, progress),
            margin: self.margin.lerp(other.margin, progress),
            transform: self.transform.lerp(other.transform, progress),
            box_shadow: BoxShadow {
                color: mix(self.box_shadow.color, other.box_shadow.color),
                ..lerp_box_shadow(self.box_shadow, other.box_shadow, progress)
            },
            // A shadow that leaves or joins `currentColor` interpolates its
            // sampled color and follows `color` again once it arrives.
            box_shadow_follows_color: if progress >= 1.0 {
                other.box_shadow_follows_color
            } else {
                self.box_shadow_follows_color && other.box_shadow_follows_color
            },
            text_shadow: TextShadow {
                color: mix(self.text_shadow.color, other.text_shadow.color),
                ..lerp_text_shadow(self.text_shadow, other.text_shadow, progress)
            },
            filter: lerp_visual_filter(self.filter, other.filter, progress),
            backdrop_filter: lerp_visual_filter(
                self.backdrop_filter,
                other.backdrop_filter,
                progress,
            ),
            font_size: self.font_size.lerp(other.font_size, progress),
            letter_spacing: self.letter_spacing.lerp(other.letter_spacing, progress),
            line_height: self.line_height.lerp(other.line_height, progress),
            gap: self.gap.lerp(other.gap, progress),
            row_gap: Some(self.row_gap.unwrap_or(self.gap).lerp(other.row_gap.unwrap_or(other.gap), progress)),
            column_gap: Some(self.column_gap.unwrap_or(self.gap).lerp(other.column_gap.unwrap_or(other.gap), progress)),
            inset_top: lerp_option_f32(self.inset_top, other.inset_top, progress),
            inset_right: lerp_option_f32(self.inset_right, other.inset_right, progress),
            inset_bottom: lerp_option_f32(self.inset_bottom, other.inset_bottom, progress),
            inset_left: lerp_option_f32(self.inset_left, other.inset_left, progress),
            visibility: lerp_visibility(self.visibility, other.visibility, progress),
            color_interpolation: other.color_interpolation,
        }
    }
}

/// Interpolate CSS's discrete visibility value at its transition edges.
///
/// Visibility becomes visible at the beginning of an entrance, but remains
/// visible until the end of an exit. Other discrete visibility values use the
/// ordinary midpoint switch.
fn lerp_visibility(from: Visibility, to: Visibility, progress: f32) -> Visibility {
    if from == to {
        return from;
    }

    let progress = progress.clamp(0.0, 1.0);
    match (from, to) {
        (_, Visibility::Visible) => Visibility::Visible,
        (Visibility::Visible, _) if progress < 1.0 => Visibility::Visible,
        _ if progress < 0.5 => from,
        _ => to,
    }
}

/// One in-flight transition instance: a single entry of one node's
/// comma-separated `transition` list.
///
/// Entries carry independent timing, so each gets its own instance rather than
/// the node sharing one.
#[derive(Debug, Clone)]
pub struct ActiveTransition {
    pub from: AnimatableStyle,
    pub to: AnimatableStyle,
    pub started_at: Instant,
    pub duration: Duration,
    pub delay: Duration,
    pub easing: Easing,
    /// The authored entry, narrowed to the properties no later entry claims.
    pub source: TransitionStyle,
    /// Position of this entry in the node's authored transition list.
    pub entry: usize,
    reversing_start: AnimatableStyle,
    reversing_factor: f32,
}

impl ActiveTransition {
    pub fn current(&self, now: Instant) -> AnimatableStyle {
        if self.duration.is_zero() {
            return self.to;
        }
        let elapsed = now.saturating_duration_since(self.started_at);
        if elapsed < self.delay {
            return self.from;
        }
        let active = elapsed - self.delay;
        let raw = (active.as_secs_f32() / self.duration.as_secs_f32()).clamp(0.0, 1.0);
        let (from, to) = AnimatableStyle::interpolation_pair(self.from, self.to);
        from.lerp(to, apply_easing(self.easing, raw))
    }

    pub fn finished(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started_at) >= self.delay + self.duration
    }

    /// The instant this instance reaches its endpoint.
    pub fn ends_at(&self) -> Instant {
        self.started_at + self.delay + self.duration
    }

    /// When [`Self::current`] can next return a different value.
    pub fn next_change(&self, now: Instant) -> NextChange {
        if self.finished(now) {
            return NextChange::Never;
        }
        let active_from = self.started_at + self.delay;
        if now < active_from {
            return NextChange::At(active_from);
        }
        let Some(steps) = step_count(self.easing) else {
            return NextChange::EveryFrame;
        };
        let raw = (now - active_from).as_secs_f64() / self.duration.as_secs_f64();
        let next_step = (raw * f64::from(steps)).floor() + 1.0;
        if next_step >= f64::from(steps) {
            return NextChange::At(self.ends_at());
        }
        NextChange::At(active_from + self.duration.mul_f64(next_step / f64::from(steps)))
    }

    /// How reconciling this instance against a removed or idle declaration is
    /// classified: reaching the endpoint completes, anything earlier cancels.
    fn ended_lifecycle(&self, now: Instant) -> AnimationLifecycle {
        if self.finished(now) {
            AnimationLifecycle::Completed
        } else {
            AnimationLifecycle::Cancelled
        }
    }
}

/// Rank used to summarise several per-entry lifecycles as one node-level
/// decision. A declaration that started or changed target outranks one that
/// merely continued, which outranks one that ended.
fn lifecycle_rank(lifecycle: AnimationLifecycle) -> u8 {
    match lifecycle {
        AnimationLifecycle::Idle => 0,
        AnimationLifecycle::Cancelled => 1,
        AnimationLifecycle::Completed => 2,
        AnimationLifecycle::Continued => 3,
        AnimationLifecycle::Replaced => 4,
        AnimationLifecycle::Reversed => 5,
        AnimationLifecycle::Started => 6,
    }
}

fn merge_lifecycle(current: AnimationLifecycle, next: AnimationLifecycle) -> AnimationLifecycle {
    if lifecycle_rank(next) > lifecycle_rank(current) {
        next
    } else {
        current
    }
}

/// Every property claimed by an entry after `index`.
///
/// CSS gives the last declaration of a property the win, so an earlier entry
/// only runs what nothing after it names. Transition lists hold a handful of
/// entries, so the quadratic scan stays cheaper than building a mask table.
fn claimed_after(entries: &[TransitionStyle], index: usize) -> TransitionProperties {
    entries[index + 1..]
        .iter()
        .fold(TransitionProperties::none(), |claimed, later| {
            claimed.union(later.properties)
        })
}

/// Per-component transition controller.
///
/// Owns the in-flight transitions keyed by retained widget identity
/// (`NodeId`). Each node holds one instance per animating entry of its
/// `transition` list, because entries carry independent duration, delay, and
/// easing. Callers that drive transitions alongside other concerns
/// (keyframes, theme restyle, dirty tracking) step nodes individually with
/// [`TransitionAnimator::step_node`]; callers that only need transitions can
/// walk a whole tree with [`TransitionAnimator::apply`].
///
/// A node is present in the map only while at least one of its entries is in
/// flight, so `is_empty` stays an honest "nothing is animating".
#[derive(Debug, Default)]
pub struct TransitionAnimator {
    active: HashMap<NodeId, Vec<ActiveTransition>>,
    /// The authored style each in-flight node is heading to. A node keeps
    /// this frame's sample in its computed style until something restyles
    /// it, so a frame that reuses the retained style reads the target from
    /// here instead of mistaking the sample for a new one.
    authored: HashMap<NodeId, AnimatableStyle>,
}

impl TransitionAnimator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.active.is_empty()
    }

    pub fn contains_key(&self, key: NodeId) -> bool {
        self.active.contains_key(&key)
    }

    pub fn clear(&mut self) {
        self.active.clear();
        self.authored.clear();
    }

    /// End every transition of `key` at once, leaving `node` with its authored
    /// values. A node nothing restyled since the last step still holds that
    /// step's sample, which no later step would replace.
    pub fn settle(&mut self, key: NodeId, node: &mut WidgetNode) {
        if node.computed_style.animated_sample
            && let Some(authored) = self.authored_target(key, AnimatableStyle::from_node(node))
        {
            authored.apply_to_node(node);
            node.computed_style.animated_sample = false;
        }
        self.active.remove(&key);
        self.authored.remove(&key);
    }

    /// `resolved` with the properties in flight at their authored values.
    fn authored_target(&self, key: NodeId, resolved: AnimatableStyle) -> Option<AnimatableStyle> {
        let authored = self.authored.get(&key)?;
        let animated = self
            .active
            .get(&key)?
            .iter()
            .fold(TransitionProperties::none(), |props, instance| {
                props.union(instance.source.properties)
            });
        Some(AnimatableStyle::selective_from(
            *authored, resolved, animated,
        ))
    }

    /// Style currently displayed for `key`: every in-flight entry's own
    /// properties layered over `base`, which supplies the node's desired value
    /// for everything no entry animates.
    pub fn displayed_style(
        &self,
        key: NodeId,
        now: Instant,
        base: AnimatableStyle,
    ) -> Option<AnimatableStyle> {
        let instances = self.active.get(&key)?;
        Some(compose(instances, base, now))
    }

    /// The unfinished transition instances for `key` — used to classify the
    /// active animation property bucket across every entry.
    pub fn unfinished(
        &self,
        key: NodeId,
        now: Instant,
    ) -> impl Iterator<Item = &ActiveTransition> + '_ {
        self.active
            .get(&key)
            .into_iter()
            .flatten()
            .filter(move |instance| !instance.finished(now))
    }

    /// Nodes needing a sample, including endpoints not yet applied.
    pub fn node_ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.active.keys().copied()
    }

    /// Drop transitions whose key left the live set or that have finished.
    pub fn retain_live(&mut self, live: &HashSet<NodeId>, now: Instant) {
        self.active.retain(|key, instances| {
            if !live.contains(key) {
                return false;
            }
            instances.retain(|instance| !instance.finished(now));
            !instances.is_empty()
        });
        let active = &self.active;
        self.authored.retain(|key, _| active.contains_key(key));
    }

    /// The earliest [`ActiveTransition::next_change`] across every instance.
    pub fn next_change(&self, now: Instant) -> NextChange {
        self.active
            .values()
            .flatten()
            .fold(NextChange::Never, |next, instance| {
                next.earliest(instance.next_change(now))
            })
    }

    pub fn has_active(&self, now: Instant) -> bool {
        self.active
            .values()
            .flatten()
            .any(|instance| !instance.finished(now))
    }

    /// Step a single keyed node toward the target described by its own
    /// `computed_style.transition`. `previous_displayed` is the value shown for
    /// this node last frame. Mutates `node`'s computed style to the current
    /// interpolated value and returns `true` if a transition is still active.
    pub fn step_node(
        &mut self,
        key: NodeId,
        node: &mut WidgetNode,
        previous_displayed: AnimatableStyle,
        now: Instant,
    ) -> bool {
        self.step_node_with_policy_state(
            key,
            node,
            previous_displayed,
            now,
            MotionPolicy::default(),
        )
        .active
    }

    /// Step a node with the caller's immutable motion snapshot. Non-essential
    /// transitions are completed immediately when reduced motion is enabled.
    pub fn step_node_with_policy(
        &mut self,
        key: NodeId,
        node: &mut WidgetNode,
        previous_displayed: AnimatableStyle,
        now: Instant,
        policy: MotionPolicy,
    ) -> bool {
        self.step_node_with_policy_state(key, node, previous_displayed, now, policy)
            .active
    }

    /// Step every entry of a node's `transition` list and report the lifecycle
    /// decision summarising them.
    ///
    /// Each entry is reconciled against its own instance from the previous
    /// frame, so a short colour fade and a long transform ease run on
    /// independent timelines instead of the node sharing one. A target that
    /// changes while an entry is running starts from the currently displayed
    /// value. If the new target is that entry's previous source, it is
    /// classified as a reversal; unrelated targets are replacements. Removing
    /// an entry before completion is a cancellation, while reaching its
    /// endpoint is completion.
    pub fn step_node_with_policy_state(
        &mut self,
        key: NodeId,
        node: &mut WidgetNode,
        previous_displayed: AnimatableStyle,
        now: Instant,
        policy: MotionPolicy,
    ) -> AnimationStep {
        self.step_node_with_layout(key, node, previous_displayed, now, policy, None)
    }

    /// Step using the current containing block for percentage size constraints.
    pub fn step_node_with_layout(
        &mut self,
        key: NodeId,
        node: &mut WidgetNode,
        previous_displayed: AnimatableStyle,
        now: Instant,
        policy: MotionPolicy,
        containing_block: Option<(f32, f32)>,
    ) -> AnimationStep {
        // A node nothing restyled since the last step still holds that step's
        // sample in the properties it animates. Reading it as the target would
        // retarget the transition at its own output — every such frame
        // restarts the ease from a lower value, so the motion jitters and
        // crawls toward its end. Only the animated properties are restored;
        // the rest keep any in-place update (a surface root's size) made since.
        let mut resolved = AnimatableStyle::from_node(node);
        resolved.containing_block = containing_block;
        // A node rebuilt this frame is sampled before layout, so its box is
        // still empty. Reading that as the target would animate the previous
        // frame's box into nothing, and leave the radius unclamped (9999px
        // against a displayed 18px). Until layout runs, the box is the one
        // already on screen.
        if node.layout.width <= 0.0 && node.layout.height <= 0.0 {
            resolved.used_width = previous_displayed.used_width;
            resolved.used_height = previous_displayed.used_height;
            resolved.border_radius = visual_border_radius(
                node.computed_style.border_radius,
                previous_displayed.used_width,
                previous_displayed.used_height,
            );
        }
        let sampled = node.computed_style.animated_sample;
        let desired = match self.authored_target(key, resolved).filter(|_| sampled) {
            Some(desired) => {
                desired.apply_to_node(node);
                desired
            }
            None => resolved,
        };
        // A missing axis uses a font-specific default. Only numeric pairs
        // provide an interpolation start.
        let previous_displayed = AnimatableStyle {
            icon_fill: icon_axis_start(previous_displayed.icon_fill, desired.icon_fill),
            icon_weight: icon_axis_start(previous_displayed.icon_weight, desired.icon_weight),
            icon_grade: icon_axis_start(previous_displayed.icon_grade, desired.icon_grade),
            icon_optical_size: icon_axis_start(
                previous_displayed.icon_optical_size,
                desired.icon_optical_size,
            ),
            ..previous_displayed
        };
        node.computed_style.animated_sample = false;
        let entry_count = node.computed_style.transitions.len();

        // The clamped visual radius is authoritative whether or not the radius
        // itself animates, so push it onto the node before any interpolation.
        if node
            .computed_style
            .transitions
            .iter()
            .any(|entry| entry.properties.animates_border_radius())
        {
            node.computed_style.border_radius = desired.border_radius;
        }

        // Reusing last frame's vector keeps continued entries allocation-free.
        let mut running = self.active.remove(&key).unwrap_or_default();
        let mut lifecycle = AnimationLifecycle::Idle;

        for index in 0..entry_count {
            let mut entry = node.computed_style.transitions[index];
            // Box geometry animates through the painted-rect layout
            // animation, which lays out once at the final state.
            entry.properties = entry
                .properties
                .difference(claimed_after(&node.computed_style.transitions, index))
                .difference(TransitionProperties::box_geometry());

            let slot = running.iter().position(|instance| instance.entry == index);
            let duration =
                policy.duration(Duration::from_millis(u64::from(entry.duration_ms)), false);
            let should_animate = !entry.properties.is_empty()
                && !duration.is_zero()
                && previous_displayed.differs(&desired, entry.properties);

            if !should_animate {
                if let Some(slot) = slot {
                    lifecycle = merge_lifecycle(lifecycle, running[slot].ended_lifecycle(now));
                    running.swap_remove(slot);
                }
                continue;
            }

            let entry_lifecycle = match slot.map(|slot| &running[slot]) {
                Some(active)
                    if !active.finished(now)
                        && target_matches(active.to, desired, entry.properties)
                        && active.source == entry =>
                {
                    AnimationLifecycle::Continued
                }
                Some(active)
                    if !active.finished(now)
                        && target_matches(active.reversing_start, desired, entry.properties) =>
                {
                    AnimationLifecycle::Reversed
                }
                Some(_) => AnimationLifecycle::Replaced,
                None => AnimationLifecycle::Started,
            };
            lifecycle = merge_lifecycle(lifecycle, entry_lifecycle);

            if entry_lifecycle == AnimationLifecycle::Continued {
                continue;
            }

            // CSS Transitions §3.1: repeated reversals retain the logical start
            // and shorten by eased distance rather than restarting a full duration.
            let (reversing_start, reversing_factor) =
                if entry_lifecycle == AnimationLifecycle::Reversed {
                    let active = &running[slot.unwrap()];
                    let elapsed = now
                        .saturating_duration_since(active.started_at)
                        .saturating_sub(active.delay);
                    let progress =
                        (elapsed.as_secs_f32() / active.duration.as_secs_f32()).clamp(0.0, 1.0);
                    let factor = (apply_easing(active.easing, progress) * active.reversing_factor
                        + 1.0
                        - active.reversing_factor)
                        .abs()
                        .clamp(0.0, 1.0);
                    (active.to, factor)
                } else {
                    (previous_displayed, 1.0)
                };
            let instance = ActiveTransition {
                from: AnimatableStyle::selective_from(
                    previous_displayed,
                    desired,
                    entry.properties,
                ),
                to: desired,
                started_at: now,
                duration: duration.mul_f64(f64::from(reversing_factor)),
                reversing_start,
                reversing_factor,
                delay: Duration::from_millis(u64::from(entry.delay_ms)),
                easing: entry.easing.into(),
                source: entry,
                entry: index,
            };
            match slot {
                Some(slot) => running[slot] = instance,
                None => running.push(instance),
            }
        }

        // Instances whose entry left the declaration entirely.
        running.retain(|instance| {
            if instance.entry < entry_count {
                return true;
            }
            lifecycle = merge_lifecycle(lifecycle, instance.ended_lifecycle(now));
            false
        });

        if running.is_empty() {
            self.authored.remove(&key);
            return AnimationStep {
                lifecycle,
                active: false,
            };
        }

        compose(&running, desired, now).apply_to_node(node);

        let before = running.len();
        running.retain(|instance| !instance.finished(now));
        if running.is_empty() {
            // Land exactly on the authored values, not the last interpolated
            // sample, so the resting style matches a fresh restyle bit for bit.
            desired.apply_to_node(node);
            self.authored.remove(&key);
            return AnimationStep {
                lifecycle: AnimationLifecycle::Completed,
                active: false,
            };
        }
        if running.len() != before {
            lifecycle = merge_lifecycle(lifecycle, AnimationLifecycle::Completed);
        }

        node.computed_style.animated_sample = true;
        self.authored.insert(key, desired);
        self.active.insert(key, running);
        AnimationStep {
            lifecycle,
            active: true,
        }
    }

    /// Walk a widget tree and step the transition for every runtime-keyed node
    /// using that node's own `computed_style.transition`. Suitable for
    /// consumers that only need transitions (no keyframes or theme
    /// orchestration). Returns `true` if any transition is active.
    pub fn apply(&mut self, tree: &mut WidgetNode, now: Instant) -> bool {
        let mut live = HashSet::new();
        let active = self.apply_node(tree, now, &mut live);
        self.retain_live(&live, now);
        active
    }

    fn apply_node(
        &mut self,
        node: &mut WidgetNode,
        now: Instant,
        live: &mut HashSet<NodeId>,
    ) -> bool {
        let mut active = false;
        if node.mesh_key().is_some() {
            let key = node.id;
            live.insert(key);
            let desired = AnimatableStyle::from_node(node);
            let previous = self.displayed_style(key, now, desired).unwrap_or(desired);
            active |= self.step_node(key, node, previous, now);
        }
        for child in &mut node.children {
            active |= self.apply_node(child, now, live);
        }
        active
    }
}

/// Layer every in-flight entry's own properties onto `base`.
///
/// Entries own disjoint property sets, so this is order-independent for
/// everything except `visibility`, which belongs to no set. The entry that
/// finishes last carries it, so a node stays visible until its slowest exit
/// transition is done.
fn compose(instances: &[ActiveTransition], base: AnimatableStyle, now: Instant) -> AnimatableStyle {
    let mut composed = base;
    let mut visibility = None;
    let mut latest_end: Option<Instant> = None;

    for instance in instances {
        let current = instance.current(now);
        composed = AnimatableStyle::overlay(composed, current, instance.source.properties);
        let ends_at = instance.ends_at();
        if latest_end.is_none_or(|end| ends_at > end) {
            latest_end = Some(ends_at);
            visibility = Some(current.visibility);
        }
    }

    if let Some(visibility) = visibility {
        composed.visibility = visibility;
    }
    composed
}

/// True if `candidate` already holds `desired` for the properties one entry
/// animates. `visibility` is compared too: it rides along with whichever
/// entries are in flight instead of belonging to a property set, so a change
/// to it re-targets every entry rather than being silently dropped.
fn target_matches(
    candidate: AnimatableStyle,
    desired: AnimatableStyle,
    props: TransitionProperties,
) -> bool {
    !candidate.differs(&desired, props) && candidate.visibility == desired.visibility
}

fn lerp_dimension(from: Dimension, to: Dimension, progress: f32) -> Dimension {
    match (from, to) {
        (Dimension::Px(a), Dimension::Px(b)) => Dimension::Px(a.lerp(b, progress)),
        (Dimension::Percent(a), Dimension::Percent(b)) => Dimension::Percent(a.lerp(b, progress)),
        _ if progress < 0.5 => from,
        _ => to,
    }
}

fn lerp_option_f32(from: Option<f32>, to: Option<f32>, progress: f32) -> Option<f32> {
    match (from, to) {
        (Some(a), Some(b)) => Some(a.lerp(b, progress)),
        // Treat None as Some(0) so None<->Some(v) transitions interpolate through zero
        (None, Some(b)) => Some((0.0f32).lerp(b, progress)),
        (Some(a), None) => Some(a.lerp(0.0, progress)),
        (None, None) => None,
    }
}

fn icon_axis_start(from: Option<f32>, to: Option<f32>) -> Option<f32> {
    to.map(|target| from.unwrap_or(target))
}

fn lerp_icon_axis(from: Option<f32>, to: Option<f32>, progress: f32) -> Option<f32> {
    from.zip(to)
        .map_or(to, |(from, to)| Some(from.lerp(to, progress)))
}

fn lerp_box_shadow(from: BoxShadow, to: BoxShadow, progress: f32) -> BoxShadow {
    BoxShadow {
        offset_x: from.offset_x.lerp(to.offset_x, progress),
        offset_y: from.offset_y.lerp(to.offset_y, progress),
        blur_radius: from.blur_radius.lerp(to.blur_radius, progress),
        spread_radius: from.spread_radius.lerp(to.spread_radius, progress),
        color: from.color.lerp(to.color, progress),
        inset: if progress < 0.5 { from.inset } else { to.inset },
    }
}

fn lerp_text_shadow(from: TextShadow, to: TextShadow, progress: f32) -> TextShadow {
    TextShadow {
        offset_x: from.offset_x.lerp(to.offset_x, progress),
        offset_y: from.offset_y.lerp(to.offset_y, progress),
        blur_radius: from.blur_radius.lerp(to.blur_radius, progress),
        color: from.color.lerp(to.color, progress),
        follows_color: from.follows_color && to.follows_color,
    }
}

/// Write an interpolated first `text-shadow` layer over `style`'s list,
/// adding the layer when the list is empty and the sample is visible.
fn apply_first_text_shadow(style: &mut ComputedStyle, shadow: TextShadow) {
    match style.text_shadows.first() {
        Some(first) if *first == shadow => {}
        Some(_) => {
            let mut shadows = style.text_shadows.to_vec();
            shadows[0] = shadow;
            style.text_shadows = shadows.into();
        }
        None if shadow.paints() => style.text_shadows = std::sync::Arc::from([shadow]),
        None => {}
    }
}

fn lerp_visual_filter(from: VisualFilter, to: VisualFilter, progress: f32) -> VisualFilter {
    VisualFilter {
        blur_radius: from.blur_radius.lerp(to.blur_radius, progress),
        // Whether the source is sampled cannot be interpolated; the target wins.
        refract: to.refract,
        refract_depth: from.refract_depth.lerp(to.refract_depth, progress),
        refract_edge: from.refract_edge.lerp(to.refract_edge, progress),
        refract_curve: from.refract_curve.lerp(to.refract_curve, progress),
        dispersion: from.dispersion.lerp(to.dispersion, progress),
        grain: from.grain.lerp(to.grain, progress),
        reflection: from.reflection.lerp(to.reflection, progress),
        // A declared amount cannot be interpolated with a default that
        // depends on the pane; the target wins.
        saturate: lerp_declared(from.saturate, to.saturate, progress),
        brightness: lerp_declared(from.brightness, to.brightness, progress),
    }
}

fn lerp_declared(from: Option<f32>, to: Option<f32>, progress: f32) -> Option<f32> {
    match (from, to) {
        (Some(from), Some(to)) => Some(from.lerp(to, progress)),
        _ => to,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core_elements::{ComputedStyle, Transform2D};

    fn node_with_style(style: ComputedStyle) -> WidgetNode {
        let mut node = WidgetNode::new("box");
        node.computed_style = style;
        node
    }

    /// Model a restyle: resolution replaces the style wholesale, which clears
    /// the animator's sample marker along with every authored value.
    fn restyle(node: &mut WidgetNode, change: impl FnOnce(&mut ComputedStyle)) {
        let mut style = ComputedStyle {
            animated_sample: false,
            ..node.computed_style.clone()
        };
        change(&mut style);
        node.computed_style = style;
    }

    #[test]
    fn from_node_clamps_border_radius_to_visible_cap() {
        let mut node = WidgetNode::new("button");
        node.layout.width = 32.0;
        node.layout.height = 28.0;
        node.computed_style.border_radius = Corners::all(9999.0);

        let style = AnimatableStyle::from_node(&node);

        // The vertical sides bind: 28 / (9999 + 9999) scales every corner to 14.
        assert_eq!(style.border_radius, Corners::all(14.0));

        node.layout.width = 30.0;
        node.layout.height = 30.0;
        node.computed_style.border_radius = Corners {
            top_left: 30.0,
            ..Corners::zero()
        };
        assert_eq!(
            AnimatableStyle::from_node(&node).border_radius.top_left,
            30.0,
            "a lone corner may span the whole side"
        );
    }

    #[test]
    fn settling_a_node_mid_flight_leaves_its_authored_value() {
        let transition = TransitionStyle {
            duration_ms: 100,
            properties: TransitionProperties {
                opacity: true,
                ..TransitionProperties::none()
            },
            ..TransitionStyle::default()
        };
        let mut node = node_with_style(ComputedStyle {
            opacity: 1.0,
            transitions: [transition].into(),
            ..ComputedStyle::default()
        });
        let mut previous = AnimatableStyle::from_node(&node);
        previous.opacity = 0.0;
        let mut animator = TransitionAnimator::new();
        assert!(animator.step_node(1, &mut node, previous, Instant::now()));
        assert!(node.computed_style.opacity < 1.0);

        animator.settle(1, &mut node);
        assert_eq!(node.computed_style.opacity, 1.0);
        assert!(!node.computed_style.animated_sample);
        assert!(animator.is_empty());
    }

    #[test]
    fn step_node_drives_opacity_transition_to_completion() {
        let transition = TransitionStyle {
            duration_ms: 100,
            properties: mesh_core_elements::TransitionProperties {
                opacity: true,
                ..mesh_core_elements::TransitionProperties::none()
            },
            ..TransitionStyle::default()
        };

        let mut animator = TransitionAnimator::new();
        let mut node = WidgetNode::new("box");
        node.computed_style.transitions = [transition].into();
        node.computed_style.opacity = 1.0;

        // Previously displayed at 0.0; target is 1.0 -> transition starts.
        let start = Instant::now();
        let previous = AnimatableStyle {
            opacity: 0.0,
            ..AnimatableStyle::from_node(&node)
        };
        let key = node.id;
        let active = animator.step_node(key, &mut node, previous, start);
        assert!(active);
        assert!(node.computed_style.opacity < 1.0);
        assert!(animator.contains_key(key));

        // A fresh tree rebuild re-asserts the desired target (1.0) each frame.
        node.computed_style.opacity = 1.0;
        let done = start + Duration::from_millis(150);
        let displayed = animator
            .displayed_style(key, done, AnimatableStyle::from_node(&node))
            .expect("in flight");
        let still_active = animator.step_node(key, &mut node, displayed, done);
        assert!(!still_active);
        assert!((node.computed_style.opacity - 1.0).abs() < 1e-4);
    }

    fn animating(properties: mesh_core_elements::TransitionProperties) -> TransitionStyle {
        TransitionStyle {
            duration_ms: 150,
            properties,
            ..TransitionStyle::default()
        }
    }

    #[test]
    fn icon_axes_follow_independent_timelines_and_keep_font_defaults() {
        let mut animator = TransitionAnimator::new();
        let mut icon = WidgetNode::new("icon");
        icon.set_mesh_key("icon");
        icon.computed_style.transitions = [
            entry(100, TransitionProperties::of_property("--icon-fill")),
            entry(200, TransitionProperties::of_property("--icon-weight")),
            entry(100, TransitionProperties::of_property("--icon-grade")),
            entry(
                200,
                TransitionProperties::of_property("--icon-optical-size"),
            ),
        ].into();
        for transition in std::sync::Arc::make_mut(&mut icon.computed_style.transitions) {
            transition.easing = mesh_core_elements::TransitionEasing::Linear;
        }
        icon.computed_style.icon_fill = Some(0.0);
        icon.computed_style.icon_weight = Some(400.0);
        icon.computed_style.icon_optical_size = Some(20.0);
        let previous = AnimatableStyle::from_node(&icon);
        icon.computed_style.icon_fill = Some(1.0);
        icon.computed_style.icon_weight = Some(600.0);
        icon.computed_style.icon_grade = Some(50.0);
        icon.computed_style.icon_optical_size = Some(40.0);
        let key = icon.id;
        let start = Instant::now();
        assert!(animator.step_node(key, &mut icon, previous, start));
        assert_eq!(icon.computed_style.icon_grade, Some(50.0));

        let half_fill = start + Duration::from_millis(50);
        assert!(animator.apply(&mut icon, half_fill));
        assert_eq!(icon.computed_style.icon_fill, Some(0.5));
        assert_eq!(icon.computed_style.icon_weight, Some(450.0));
        assert_eq!(icon.computed_style.icon_optical_size, Some(25.0));

        let previous = AnimatableStyle::from_node(&icon);
        restyle(&mut icon, |style| {
            style.icon_fill = Some(1.0);
            style.icon_weight = Some(600.0);
            style.icon_grade = Some(150.0);
            style.icon_optical_size = None;
        });
        assert!(animator.step_node(key, &mut icon, previous, half_fill));
        assert_eq!(icon.computed_style.icon_optical_size, None);
        assert!(animator.apply(&mut icon, start + Duration::from_millis(100)));
        assert_eq!(icon.computed_style.icon_fill, Some(1.0));
        assert_eq!(icon.computed_style.icon_weight, Some(500.0));
        assert_eq!(icon.computed_style.icon_grade, Some(100.0));

        assert!(!animator.apply(&mut icon, start + Duration::from_millis(200)));
        assert_eq!(icon.computed_style.icon_weight, Some(600.0));
        assert_eq!(icon.computed_style.icon_grade, Some(150.0));
        assert_eq!(icon.computed_style.icon_optical_size, None);
    }

    #[test]
    fn a_rebuilt_node_before_layout_keeps_the_clamped_radius_on_screen() {
        // A pill (`border-radius: 9999px`) in a 36px box is displayed at 18px.
        // The same node rebuilt and sampled before layout has no box to clamp
        // against and must not read 9999px as a new target.
        let mut node = WidgetNode::new("input");
        node.computed_style.border_radius = Corners::all(9999.0);
        node.computed_style.transitions = [animating(mesh_core_elements::TransitionProperties {
            border_radius: true,
            ..mesh_core_elements::TransitionProperties::none()
        })].into();
        let laid_out = mesh_core_elements::LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 36.0,
        };
        let previous = AnimatableStyle::from_style_and_layout(&node.computed_style, laid_out);
        assert_eq!(previous.border_radius, Corners::all(18.0));

        let mut animator = TransitionAnimator::new();
        let key = node.id;
        assert!(!animator.step_node(key, &mut node, previous, Instant::now()));
        assert!(!animator.contains_key(key));
        assert_eq!(node.computed_style.border_radius, Corners::all(18.0));
    }

    #[test]
    fn a_rebuilt_node_before_layout_does_not_shrink_to_nothing() {
        let mut node = WidgetNode::new("text");
        node.computed_style.transitions = [animating(mesh_core_elements::TransitionProperties {
            width: true,
            height: true,
            ..mesh_core_elements::TransitionProperties::none()
        })].into();
        let laid_out = mesh_core_elements::LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 435.0,
            height: 45.0,
        };
        let previous = AnimatableStyle::from_style_and_layout(&node.computed_style, laid_out);

        let mut animator = TransitionAnimator::new();
        let key = node.id;
        assert!(
            !animator.step_node(key, &mut node, previous, Instant::now()),
            "a node with no layout yet must not animate toward a zero size"
        );
        assert!(!animator.contains_key(key));
    }

    #[test]
    fn box_geometry_transitions_leave_size_changes_to_the_layout_animation() {
        let mut node = WidgetNode::new("box");
        node.computed_style.transitions = [animating(mesh_core_elements::TransitionProperties {
            width: true,
            ..mesh_core_elements::TransitionProperties::none()
        })].into();
        let layout = |width| mesh_core_elements::LayoutRect {
            x: 0.0,
            y: 0.0,
            width,
            height: 36.0,
        };
        node.computed_style.width = mesh_core_elements::style::Dimension::Px(200.0);
        node.layout = layout(200.0);
        let mut earlier = node.computed_style.clone();
        earlier.width = mesh_core_elements::style::Dimension::Px(100.0);
        let previous = AnimatableStyle::from_style_and_layout(&earlier, layout(100.0));
        let mut animator = TransitionAnimator::new();
        let key = node.id;
        assert!(!animator.step_node(key, &mut node, previous, Instant::now()));
        assert!(!animator.contains_key(key));
        assert_eq!(
            node.computed_style.width,
            mesh_core_elements::style::Dimension::Px(200.0)
        );
    }

    #[test]
    fn a_frame_without_restyle_does_not_retarget_at_the_last_sample() {
        // A hover `scale(1.05)`: frames that reuse the retained style still
        // hold the previous sample. Treating it as the target retargeted the
        // transition every such frame, so the scale bounced back and forth.
        let transition = TransitionStyle {
            duration_ms: 100,
            easing: mesh_core_elements::TransitionEasing::Linear,
            properties: mesh_core_elements::TransitionProperties {
                transform: true,
                ..mesh_core_elements::TransitionProperties::none()
            },
            ..TransitionStyle::default()
        };
        let mut style = ComputedStyle {
            transitions: [transition].into(),
            ..ComputedStyle::default()
        };
        style.transform.scale_x = 1.05;
        style.transform.scale_y = 1.05;
        let mut node = node_with_style(style.clone());
        let key = node.id;
        let mut animator = TransitionAnimator::new();

        let start = Instant::now();
        let rest = AnimatableStyle {
            transform: Transform2D::default(),
            ..AnimatableStyle::from_node(&node)
        };
        assert!(animator.step_node(key, &mut node, rest, start));

        let mut last = node.computed_style.transform.scale_x;
        for ms in [25, 50, 75] {
            let now = start + Duration::from_millis(ms);
            let displayed = animator
                .displayed_style(key, now, AnimatableStyle::from_node(&node))
                .expect("in flight");
            assert!(animator.step_node(key, &mut node, displayed, now));
            let scale = node.computed_style.transform.scale_x;
            let expected = 1.0 + 0.05 * ms as f32 / 100.0;
            assert!(scale > last, "scale went back from {last} to {scale}");
            assert!((scale - expected).abs() < 1e-4, "{scale} != {expected}");
            last = scale;
        }

        // A real restyle resolves a fresh style, so a new target still wins.
        style.transform = Transform2D::default();
        node.computed_style = style;
        let now = start + Duration::from_millis(80);
        let displayed = animator
            .displayed_style(key, now, AnimatableStyle::from_node(&node))
            .expect("in flight");
        let step = animator.step_node_with_policy_state(
            key,
            &mut node,
            displayed,
            now,
            MotionPolicy::default(),
        );
        assert_eq!(step.lifecycle, AnimationLifecycle::Reversed);
    }

    #[test]
    fn transitions_mix_colors_in_the_authored_method() {
        let red = Color { r: 255, g: 0, b: 0, a: 255 };
        let method = ColorInterpolation::from_css("in oklch longer hue").unwrap();
        let mut node = WidgetNode::new("box");
        node.computed_style.color_interpolation = method;
        node.computed_style.background_color = Color::TRANSPARENT;
        node.computed_style.border_color.left = Color::BLACK;
        node.computed_style.transitions = [TransitionStyle {
            duration_ms: 100,
            easing: mesh_core_elements::TransitionEasing::Linear,
            properties: TransitionProperties::all(),
            ..Default::default()
        }]
        .into();
        let desired = AnimatableStyle::from_node(&node);
        let previous = AnimatableStyle {
            background_color: red,
            border_color: BorderColors::all(red),
            color_interpolation: ColorInterpolation::Auto,
            ..desired
        };
        let mut animator = TransitionAnimator::new();
        let start = Instant::now();
        let key = node.id;
        animator.step_node(key, &mut node, previous, start);
        let halfway = start + Duration::from_millis(50);
        let shown = animator.displayed_style(key, halfway, desired).unwrap();
        assert_eq!(shown.background_color, method.mix(red, Color::TRANSPARENT, 0.5));
        assert_eq!(shown.border_color.left, method.mix(red, Color::BLACK, 0.5));
        let end = start + Duration::from_millis(100);
        let shown = animator.displayed_style(key, end, desired).unwrap();
        assert!(!animator.step_node(key, &mut node, shown, end));
        assert_eq!(AnimatableStyle::from_node(&node), desired);
    }

    #[test]
    fn repeated_reversals_shorten_by_eased_distance() {
        let mut node = WidgetNode::new("box");
        node.computed_style.opacity = 1.0;
        node.computed_style.transitions = [TransitionStyle {
            duration_ms: 100,
            easing: mesh_core_elements::TransitionEasing::Linear,
            properties: TransitionProperties::of_property("opacity"),
            ..Default::default()
        }].into();
        let previous = AnimatableStyle {
            opacity: 0.0,
            ..AnimatableStyle::from_node(&node)
        };
        let mut animator = TransitionAnimator::new();
        let start = Instant::now();
        let key = node.id;
        animator.step_node(key, &mut node, previous, start);
        for (elapsed, target, duration) in [(50, 0.0, 50), (75, 1.0, 75)] {
            let now = start + Duration::from_millis(elapsed);
            let displayed = animator.displayed_style(key, now, previous).unwrap();
            restyle(&mut node, |style| style.opacity = target);
            let step = animator.step_node_with_policy_state(
                key,
                &mut node,
                displayed,
                now,
                MotionPolicy::default(),
            );
            assert_eq!(step.lifecycle, AnimationLifecycle::Reversed);
            assert_eq!(
                animator.unfinished(key, now).next().unwrap().duration,
                Duration::from_millis(duration)
            );
        }
    }

    #[test]
    fn transition_reversal_starts_from_the_current_displayed_value() {
        let transition = TransitionStyle {
            duration_ms: 100,
            properties: mesh_core_elements::TransitionProperties {
                opacity: true,
                ..mesh_core_elements::TransitionProperties::none()
            },
            ..TransitionStyle::default()
        };
        let mut animator = TransitionAnimator::new();
        let mut node = WidgetNode::new("box");
        node.computed_style.transitions = [transition].into();
        node.computed_style.opacity = 1.0;
        let previous = AnimatableStyle {
            opacity: 0.0,
            ..AnimatableStyle::from_node(&node)
        };
        let start = Instant::now();
        let key = node.id;

        assert_eq!(
            animator
                .step_node_with_policy_state(
                    key,
                    &mut node,
                    previous,
                    start,
                    MotionPolicy::default(),
                )
                .lifecycle,
            AnimationLifecycle::Started
        );

        let halfway = start + Duration::from_millis(50);
        let displayed = animator
            .displayed_style(key, halfway, AnimatableStyle::from_node(&node))
            .expect("active transition");
        restyle(&mut node, |style| style.opacity = 0.0);
        let step = animator.step_node_with_policy_state(
            key,
            &mut node,
            displayed,
            halfway,
            MotionPolicy::default(),
        );

        assert_eq!(step.lifecycle, AnimationLifecycle::Reversed);
        assert!(step.active);
        assert!((node.computed_style.opacity - displayed.opacity).abs() < 0.01);
    }

    #[test]
    fn transition_replacement_and_cancellation_are_explicit() {
        let transition = TransitionStyle {
            duration_ms: 100,
            properties: mesh_core_elements::TransitionProperties {
                opacity: true,
                ..mesh_core_elements::TransitionProperties::none()
            },
            ..TransitionStyle::default()
        };
        let mut animator = TransitionAnimator::new();
        let mut node = WidgetNode::new("box");
        node.computed_style.transitions = [transition].into();
        node.computed_style.opacity = 1.0;
        let previous = AnimatableStyle {
            opacity: 0.0,
            ..AnimatableStyle::from_node(&node)
        };
        let start = Instant::now();
        let key = node.id;
        assert_eq!(
            animator
                .step_node_with_policy_state(
                    key,
                    &mut node,
                    previous,
                    start,
                    MotionPolicy::default(),
                )
                .lifecycle,
            AnimationLifecycle::Started
        );

        let replacement_time = start + Duration::from_millis(20);
        let displayed = animator
            .displayed_style(key, replacement_time, AnimatableStyle::from_node(&node))
            .expect("active transition");
        restyle(&mut node, |style| style.opacity = 0.5);
        let replaced = animator.step_node_with_policy_state(
            key,
            &mut node,
            displayed,
            replacement_time,
            MotionPolicy::default(),
        );
        assert_eq!(replaced.lifecycle, AnimationLifecycle::Replaced);
        assert!(replaced.active);

        node.computed_style.transitions = Default::default();
        let cancelled = animator.step_node_with_policy_state(
            key,
            &mut node,
            displayed,
            replacement_time + Duration::from_millis(10),
            MotionPolicy::default(),
        );
        assert_eq!(cancelled.lifecycle, AnimationLifecycle::Cancelled);
        assert!(!cancelled.active);
        assert!(!animator.contains_key(key));
    }

    fn entry(
        duration_ms: u32,
        properties: mesh_core_elements::TransitionProperties,
    ) -> TransitionStyle {
        TransitionStyle {
            duration_ms,
            properties,
            ..TransitionStyle::default()
        }
    }

    fn opacity_and_transform_node() -> WidgetNode {
        let mut node = WidgetNode::new("box");
        node.computed_style.transitions = [
            entry(
                100,
                mesh_core_elements::TransitionProperties {
                    opacity: true,
                    ..mesh_core_elements::TransitionProperties::none()
                },
            ),
            entry(
                400,
                mesh_core_elements::TransitionProperties {
                    transform: true,
                    ..mesh_core_elements::TransitionProperties::none()
                },
            ),
        ].into();
        node.computed_style.opacity = 1.0;
        node.computed_style.transform = Transform2D {
            translate_x: 100.0,
            ..Transform2D::IDENTITY
        };
        node
    }

    #[test]
    fn every_transition_entry_runs_on_its_own_timeline() {
        let mut animator = TransitionAnimator::new();
        let mut node = opacity_and_transform_node();
        let key = node.id;
        let desired = AnimatableStyle::from_node(&node);
        let previous = AnimatableStyle {
            opacity: 0.0,
            transform: Transform2D::IDENTITY,
            ..desired
        };

        let start = Instant::now();
        assert!(animator.step_node(key, &mut node, previous, start));

        // Halfway through the short entry and an eighth into the long one, both
        // properties must be moving. Reading only the first entry left the
        // transform pinned at its target from the very first frame.
        node.computed_style = opacity_and_transform_node().computed_style;
        let halfway = start + Duration::from_millis(50);
        let displayed = animator
            .displayed_style(key, halfway, AnimatableStyle::from_node(&node))
            .expect("in flight");
        assert!(displayed.opacity > 0.0 && displayed.opacity < 1.0);
        assert!(displayed.transform.translate_x > 0.0);
        assert!(displayed.transform.translate_x < 100.0);
        assert!(displayed.transform.translate_x < displayed.opacity * 100.0);
        assert!(animator.step_node(key, &mut node, displayed, halfway));

        // The short entry completes on its own schedule while the long one keeps
        // running.
        node.computed_style = opacity_and_transform_node().computed_style;
        let short_done = start + Duration::from_millis(100);
        let displayed = animator
            .displayed_style(key, short_done, AnimatableStyle::from_node(&node))
            .expect("in flight");
        assert!((displayed.opacity - 1.0).abs() < 1e-4);
        assert!(displayed.transform.translate_x < 100.0);
        assert!(animator.step_node(key, &mut node, displayed, short_done));
        assert_eq!(animator.unfinished(key, short_done).count(), 1);

        // The long entry reaches its own endpoint 300ms later.
        node.computed_style = opacity_and_transform_node().computed_style;
        let long_done = start + Duration::from_millis(400);
        let displayed = animator
            .displayed_style(key, long_done, AnimatableStyle::from_node(&node))
            .expect("in flight");
        assert!((displayed.transform.translate_x - 100.0).abs() < 1e-3);
        assert!(!animator.step_node(key, &mut node, displayed, long_done));
        assert!(!animator.contains_key(key));
    }

    #[test]
    fn a_sampled_color_reaches_the_properties_that_follow_it() {
        let mut node = WidgetNode::new("box");
        node.computed_style.color = Color::WHITE;
        node.computed_style.current_color.border_top = true;
        node.computed_style.border_color.top = Color::WHITE;

        let sample = AnimatableStyle {
            color: Color::BLACK,
            ..AnimatableStyle::from_node(&node)
        };
        sample.apply_to_node(&mut node);
        assert_eq!(node.computed_style.border_color.top, Color::BLACK);
        assert_eq!(node.computed_style.border_color.left, Color::TRANSPARENT);
    }

    #[test]
    fn a_sampled_color_reaches_current_color_shadows_and_gradient_stops() {
        let mut node = WidgetNode::new("box");
        node.computed_style.color = Color::WHITE;
        node.computed_style.box_shadow = BoxShadow {
            blur_radius: 2.0,
            color: Color::WHITE,
            ..BoxShadow::NONE
        };
        node.computed_style.additional_box_shadows = vec![BoxShadow {
            blur_radius: 4.0,
            color: Color::WHITE,
            ..BoxShadow::NONE
        }];
        node.computed_style.background_paint =
            mesh_core_elements::style::BackgroundPaint::MultiStopLinearGradient(vec![
                Color::WHITE,
                Color::TRANSPARENT,
                Color::WHITE,
            ]);
        node.computed_style.current_color.box_shadows = 0b11;
        node.computed_style.current_color.gradient_stops = 0b100;

        let sample = AnimatableStyle {
            color: Color::BLACK,
            ..AnimatableStyle::from_node(&node)
        };
        assert!(sample.box_shadow_follows_color);
        sample.apply_to_node(&mut node);
        let style = &node.computed_style;
        assert_eq!(style.box_shadow.color, Color::BLACK);
        assert_eq!(style.additional_box_shadows[0].color, Color::BLACK);
        assert_eq!(
            style.background_paint,
            mesh_core_elements::style::BackgroundPaint::MultiStopLinearGradient(vec![
                Color::WHITE,
                Color::TRANSPARENT,
                Color::BLACK,
            ])
        );
    }

    #[test]
    fn a_shadow_joining_current_color_interpolates_its_color_until_it_arrives() {
        let mut node = WidgetNode::new("box");
        node.computed_style.color = Color::WHITE;
        let target = AnimatableStyle {
            box_shadow: BoxShadow {
                blur_radius: 2.0,
                color: Color::WHITE,
                ..BoxShadow::NONE
            },
            box_shadow_follows_color: true,
            ..AnimatableStyle::from_node(&node)
        };
        let start = AnimatableStyle {
            box_shadow: BoxShadow {
                blur_radius: 2.0,
                color: Color::BLACK,
                ..BoxShadow::NONE
            },
            box_shadow_follows_color: false,
            ..target
        };
        let middle = start.lerp(target, 0.5);
        assert!(!middle.box_shadow_follows_color);
        middle.apply_to_node(&mut node);
        assert_ne!(node.computed_style.box_shadow.color, Color::WHITE);
        assert_ne!(node.computed_style.box_shadow.color, Color::BLACK);
        assert!(start.lerp(target, 1.0).box_shadow_follows_color);
    }

    #[test]
    fn a_later_entry_wins_a_property_an_earlier_one_also_names() {
        let colour = mesh_core_elements::TransitionProperties {
            color: true,
            ..mesh_core_elements::TransitionProperties::none()
        };
        let mut animator = TransitionAnimator::new();
        let mut node = WidgetNode::new("box");
        node.computed_style.transitions = [entry(400, colour), entry(100, colour)].into();
        node.computed_style.color = Color::WHITE;

        let desired = AnimatableStyle::from_node(&node);
        let previous = AnimatableStyle {
            color: Color::TRANSPARENT,
            ..desired
        };
        let key = node.id;
        let start = Instant::now();
        assert!(animator.step_node(key, &mut node, previous, start));
        // Only the winning entry is in flight; the shadowed one runs nothing.
        assert_eq!(animator.unfinished(key, start).count(), 1);

        node.computed_style.color = Color::WHITE;
        let done = start + Duration::from_millis(100);
        let displayed = animator
            .displayed_style(key, done, AnimatableStyle::from_node(&node))
            .expect("in flight");
        assert_eq!(displayed.color, Color::WHITE);
        assert!(!animator.step_node(key, &mut node, displayed, done));
    }

    #[test]
    fn retargeting_one_entry_leaves_another_entrys_timeline_alone() {
        let mut animator = TransitionAnimator::new();
        let mut node = opacity_and_transform_node();
        let key = node.id;
        let desired = AnimatableStyle::from_node(&node);
        let previous = AnimatableStyle {
            opacity: 0.0,
            transform: Transform2D::IDENTITY,
            ..desired
        };

        let start = Instant::now();
        assert!(animator.step_node(key, &mut node, previous, start));

        // A new opacity target mid-flight retargets only the opacity entry.
        node.computed_style = opacity_and_transform_node().computed_style;
        node.computed_style.opacity = 0.25;
        let halfway = start + Duration::from_millis(50);
        let displayed = animator
            .displayed_style(key, halfway, AnimatableStyle::from_node(&node))
            .expect("in flight");
        let step = animator.step_node_with_policy_state(
            key,
            &mut node,
            displayed,
            halfway,
            MotionPolicy::default(),
        );
        assert_eq!(step.lifecycle, AnimationLifecycle::Replaced);

        let transform_entry = animator
            .unfinished(key, halfway)
            .find(|instance| instance.entry == 1)
            .expect("transform entry still running");
        assert_eq!(transform_entry.started_at, start);
        assert_eq!(transform_entry.to.transform.translate_x, 100.0);
    }

    #[test]
    fn visibility_transition_preserves_previous_value_until_completion() {
        let transition = TransitionStyle {
            duration_ms: 100,
            properties: mesh_core_elements::TransitionProperties {
                opacity: true,
                ..mesh_core_elements::TransitionProperties::none()
            },
            ..TransitionStyle::default()
        };
        let mut animator = TransitionAnimator::new();
        let mut node = WidgetNode::new("box");
        node.computed_style.transitions = [transition].into();
        node.computed_style.opacity = 1.0;
        node.computed_style.visibility = Visibility::Hidden;

        let previous = AnimatableStyle {
            opacity: 0.0,
            visibility: Visibility::Visible,
            ..AnimatableStyle::from_node(&node)
        };
        let start = Instant::now();
        let key = node.id;

        assert!(animator.step_node(key, &mut node, previous, start));
        assert_eq!(node.computed_style.visibility, Visibility::Visible);

        node.computed_style.opacity = 1.0;
        node.computed_style.visibility = Visibility::Hidden;
        let halfway = start + Duration::from_millis(50);
        let displayed = animator
            .displayed_style(key, halfway, AnimatableStyle::from_node(&node))
            .expect("active transition");
        assert!(animator.step_node(key, &mut node, displayed, halfway));
        assert_eq!(node.computed_style.visibility, Visibility::Visible);

        node.computed_style.opacity = 1.0;
        node.computed_style.visibility = Visibility::Hidden;
        let done = start + Duration::from_millis(100);
        let displayed = animator
            .displayed_style(key, done, AnimatableStyle::from_node(&node))
            .expect("active transition");
        assert!(!animator.step_node(key, &mut node, displayed, done));
        assert_eq!(node.computed_style.visibility, Visibility::Hidden);
    }

    #[test]
    fn visibility_interpolation_enters_at_start_and_exits_at_end() {
        let mut visible = AnimatableStyle::from_node(&WidgetNode::new("box"));
        visible.visibility = Visibility::Visible;
        let mut hidden = visible;
        hidden.visibility = Visibility::Hidden;

        assert_eq!(hidden.lerp(visible, 0.0).visibility, Visibility::Visible);
        assert_eq!(visible.lerp(hidden, 0.5).visibility, Visibility::Visible);
        assert_eq!(visible.lerp(hidden, 1.0).visibility, Visibility::Hidden);
    }

    #[test]
    fn reduced_motion_completes_nonessential_transition_immediately() {
        let transition = TransitionStyle {
            duration_ms: 100,
            properties: mesh_core_elements::TransitionProperties {
                opacity: true,
                ..mesh_core_elements::TransitionProperties::none()
            },
            ..TransitionStyle::default()
        };

        let mut animator = TransitionAnimator::new();
        let mut node = WidgetNode::new("box");
        node.computed_style.transitions = [transition].into();
        node.computed_style.opacity = 1.0;
        let previous = AnimatableStyle {
            opacity: 0.0,
            ..AnimatableStyle::from_node(&node)
        };

        let active = animator.step_node_with_policy(
            node.id,
            &mut node,
            previous,
            Instant::now(),
            MotionPolicy::new(true),
        );

        assert!(!active);
        assert_eq!(node.computed_style.opacity, 1.0);
        assert!(!animator.contains_key(node.id));
    }

    #[test]
    fn animatable_style_round_trips_node_fields() {
        let style = ComputedStyle {
            opacity: 0.5,
            font_size: 18.0,
            gap: 12.0,
            ..ComputedStyle::default()
        };
        let node = node_with_style(style.clone());
        let snapshot = AnimatableStyle::from_node(&node);

        let mut target = WidgetNode::new("box");
        snapshot.apply_to_node(&mut target);
        assert_eq!(target.computed_style.opacity, style.opacity);
        assert_eq!(target.computed_style.font_size, style.font_size);
        assert_eq!(target.computed_style.gap, style.gap);
    }

    #[test]
    fn animatable_style_interpolates_transition_safe_fields() {
        let from = AnimatableStyle {
            used_width: 10.0,
            used_height: 10.0,
            containing_block: None,
            border_radius: Corners::zero(),
            border_width: Edges::zero(),
            opacity: 0.0,
            background_color: Color::TRANSPARENT,
            border_color: BorderColors::all(Color::TRANSPARENT),
            color: Color::TRANSPARENT,
            icon_fill: None,
            icon_weight: None,
            icon_grade: None,
            icon_optical_size: None,
            width: Dimension::Px(10.0),
            height: Dimension::Px(10.0),
            min_width: Dimension::Auto,
            max_width: Dimension::Auto,
            min_height: Dimension::Auto,
            max_height: Dimension::Auto,
            padding: Edges::zero(),
            margin: Edges::zero(),
            transform: Transform2D::IDENTITY,
            box_shadow: BoxShadow::NONE,
            box_shadow_follows_color: false,
            text_shadow: TextShadow::NONE,
            filter: VisualFilter::NONE,
            backdrop_filter: VisualFilter::NONE,
            font_size: 10.0,
            letter_spacing: 0.0,
            line_height: 1.0,
            gap: 0.0,
            row_gap: None,
            column_gap: None,
            inset_top: Some(0.0),
            inset_right: None,
            inset_bottom: None,
            inset_left: None,
            visibility: Visibility::Visible,
            color_interpolation: ColorInterpolation::Auto,
        };
        let to = AnimatableStyle {
            opacity: 1.0,
            background_color: Color::WHITE,
            color: Color::WHITE,
            padding: Edges::all(20.0),
            transform: Transform2D {
                translate_x: 40.0,
                ..Transform2D::IDENTITY
            },
            font_size: 20.0,
            gap: 16.0,
            inset_top: Some(20.0),
            ..from
        };

        let mid = from.lerp(to, 0.5);
        assert!((mid.opacity - 0.5).abs() < 0.001);
        assert_eq!(mid.background_color.r, 128);
        assert_eq!(mid.padding.top, 10.0);
        assert_eq!(mid.transform.translate_x, 20.0);
        assert_eq!(mid.font_size, 15.0);
        assert_eq!(mid.gap, 8.0);
        assert_eq!(mid.inset_top, Some(10.0));
    }

    #[test]
    fn text_shadow_interpolates_its_first_layer_and_writes_it_back() {
        let mut node = WidgetNode::new("text");
        let from = AnimatableStyle::from_node(&node);
        assert_eq!(from.text_shadow, TextShadow::NONE);
        let shadow = TextShadow {
            offset_x: 4.0,
            offset_y: 2.0,
            blur_radius: 6.0,
            color: Color::BLACK,
            follows_color: false,
        };
        let to = AnimatableStyle {
            text_shadow: shadow,
            ..from
        };
        let props = TransitionProperties::of_property("text-shadow");
        assert!(from.differs(&to, props));
        assert!(!from.differs(&to, TransitionProperties::of_property("box-shadow")));

        from.lerp(to, 0.5).apply_to_node(&mut node);
        let painted = node.computed_style.text_shadows[0];
        assert_eq!((painted.offset_x, painted.offset_y, painted.blur_radius), (2.0, 1.0, 3.0));
        assert!(painted.color.a > 0 && painted.color.a < 255);

        node.computed_style.text_shadows = std::sync::Arc::from([shadow, shadow]);
        from.apply_to_node(&mut node);
        assert_eq!(node.computed_style.text_shadows[..], [TextShadow::NONE, shadow]);
    }

    fn timed_transition(easing: Easing, delay_ms: u64, started_at: Instant) -> ActiveTransition {
        let style = AnimatableStyle::from_node(&WidgetNode::new("box"));
        ActiveTransition {
            from: style,
            to: style,
            started_at,
            duration: Duration::from_millis(1000),
            delay: Duration::from_millis(delay_ms),
            easing,
            source: TransitionStyle::default(),
            entry: 0,
            reversing_start: style,
            reversing_factor: 1.0,
        }
    }

    #[test]
    fn transition_holds_through_its_delay_and_step_plateaus() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let delayed = timed_transition(Easing::Linear, 300, start);
        assert_eq!(delayed.next_change(start), NextChange::At(start + ms(300)));
        assert_eq!(delayed.next_change(start + ms(400)), NextChange::EveryFrame);

        let stepped = timed_transition(
            Easing::Steps(4, mesh_core_elements::StepPosition::JumpEnd),
            0,
            start,
        );
        assert_eq!(
            stepped.next_change(start + ms(10)),
            NextChange::At(start + ms(250))
        );
        assert_eq!(
            stepped.next_change(start + ms(600)),
            NextChange::At(start + ms(750))
        );
        assert_eq!(
            stepped.next_change(start + ms(800)),
            NextChange::At(start + ms(1000))
        );
        assert_eq!(stepped.next_change(start + ms(1000)), NextChange::Never);
    }
}
