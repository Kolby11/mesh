use super::*;

/// One gap track: an absolute length, or a multiple of the node's font size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum GapLength {
    Px(f32),
    Em(f32),
}

impl GapLength {
    fn px(self) -> Option<f32> {
        match self {
            Self::Px(value) => Some(value),
            Self::Em(_) => None,
        }
    }

    fn em(self) -> Option<f32> {
        match self {
            Self::Px(_) => None,
            Self::Em(value) => Some(value),
        }
    }
}

pub(super) fn parse_gap_length(value: &str) -> GapLength {
    let value = value.trim();
    match value.strip_suffix("em") {
        Some(number) if !number.ends_with('r') => {
            GapLength::Em(number.trim_end().parse().unwrap_or(0.0))
        }
        _ => GapLength::Px(parse_px(value)),
    }
}

pub(super) fn parse_gap_shorthand(value: &str) -> (GapLength, GapLength) {
    let mut values = value.split_whitespace();
    let row = values.next().map(parse_gap_length).unwrap_or(GapLength::Px(0.0));
    let column = values.next().map(parse_gap_length).unwrap_or(row);
    (row, column)
}

impl ComputedStyle {
    pub(super) fn set_gap(&mut self, row: GapLength, column: GapLength) {
        self.gap = row.px().unwrap_or(0.0);
        self.row_gap = None;
        self.column_gap = column.px().filter(|column| *column != self.gap);
        self.gap_em = GapEm {
            row: row.em(),
            column: column.em(),
        };
        self.resolve_font_lengths();
    }

    pub(super) fn set_row_gap(&mut self, value: GapLength) {
        self.row_gap = value.px();
        self.gap_em.row = value.em();
        self.resolve_font_lengths();
    }

    pub(super) fn set_column_gap(&mut self, value: GapLength) {
        self.column_gap = value.px();
        self.gap_em.column = value.em();
        self.resolve_font_lengths();
    }
}

pub(super) fn parse_edges_shorthand(value: &str) -> Edges {
    let mut values = [0.0; 4];
    let mut len = 0;
    for token in shorthand_tokens(value).take(4) {
        values[len] = parse_px(token);
        len += 1;
    }

    match len {
        1 => Edges::all(values[0]),
        2 => Edges {
            top: values[0],
            right: values[1],
            bottom: values[0],
            left: values[1],
        },
        3 => Edges {
            top: values[0],
            right: values[1],
            bottom: values[2],
            left: values[1],
        },
        4 => Edges {
            top: values[0],
            right: values[1],
            bottom: values[2],
            left: values[3],
        },
        _ => Edges::zero(),
    }
}

pub fn parse_transform(value: &str) -> Transform2D {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed == "none" {
        return Transform2D::IDENTITY;
    }

    let mut transform = Transform2D::IDENTITY;
    let mut rest = trimmed;
    while !rest.is_empty() {
        rest = rest.trim_start();
        let Some(open) = rest.find('(') else {
            break;
        };
        let name = rest[..open].trim();
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find(')') else {
            break;
        };
        let args_str = &after_open[..close];
        let mut args = [0.0; 2];
        let mut args_len = 0;
        let mut angle_arg = None;
        for token in args_str
            .split(|c: char| c == ',' || c.is_whitespace())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if angle_arg.is_none() {
                angle_arg = Some(parse_transform_angle(token));
            }
            if args_len < args.len() {
                args[args_len] = parse_transform_length(token);
                args_len += 1;
            }
        }

        match name {
            "translate" => {
                if args_len > 0 {
                    transform.translate_x += args[0];
                }
                if args_len > 1 {
                    transform.translate_y += args[1];
                }
            }
            "translateX" if args_len > 0 => {
                transform.translate_x += args[0];
            }
            "translateY" if args_len > 0 => {
                transform.translate_y += args[0];
            }
            "scale" if args_len > 0 => {
                let sx = args[0];
                transform.scale_x *= sx;
                let sy = if args_len > 1 { args[1] } else { sx };
                transform.scale_y *= sy;
            }
            "scaleX" if args_len > 0 => {
                transform.scale_x *= args[0];
            }
            "scaleY" if args_len > 0 => {
                transform.scale_y *= args[0];
            }
            "rotate" => {
                if let Some(angle) = angle_arg {
                    transform.rotation += angle;
                }
            }
            "skew" => {
                let mut angles = args_str
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(parse_transform_angle);
                transform.skew_x += angles.next().unwrap_or(0.0);
                transform.skew_y += angles.next().unwrap_or(0.0);
            }
            "skewX" => {
                if let Some(angle) = angle_arg {
                    transform.skew_x += angle;
                }
            }
            "skewY" => {
                if let Some(angle) = angle_arg {
                    transform.skew_y += angle;
                }
            }
            _ => {}
        }

        rest = &after_open[close + 1..];
    }
    transform
}

pub(super) fn parse_transform_length(token: &str) -> f32 {
    let token = token.trim();
    if let Some(rest) = token.strip_suffix("px") {
        rest.trim().parse::<f32>().unwrap_or(0.0)
    } else {
        token.parse::<f32>().unwrap_or(0.0)
    }
}

pub(super) fn parse_transform_angle(token: &str) -> f32 {
    let token = token.trim();
    if let Some(rest) = token.strip_suffix("deg") {
        rest.trim().parse::<f32>().unwrap_or(0.0).to_radians()
    } else if let Some(rest) = token.strip_suffix("turn") {
        rest.trim().parse::<f32>().unwrap_or(0.0) * std::f32::consts::TAU
    } else if let Some(rest) = token.strip_suffix("rad") {
        rest.trim().parse::<f32>().unwrap_or(0.0)
    } else {
        token.parse::<f32>().unwrap_or(0.0).to_radians()
    }
}

pub(super) fn parse_corners_shorthand(value: &str) -> Corners {
    let edges = parse_edges_shorthand(value);
    Corners {
        top_left: edges.top,
        top_right: edges.right,
        bottom_right: edges.bottom,
        bottom_left: edges.left,
    }
}

/// A color property's value: a concrete color, or the node's own `color`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ColorValue {
    Current,
    Color(Color),
}

impl ColorValue {
    pub(super) const TRANSPARENT: Self = Self::Color(Color::TRANSPARENT);
}

pub(super) fn parse_color_value(value: &str) -> Option<ColorValue> {
    if value.trim().eq_ignore_ascii_case("currentcolor") {
        Some(ColorValue::Current)
    } else {
        Color::from_css(value).map(ColorValue::Color)
    }
}

impl ComputedStyle {
    fn set_color_value(&mut self, value: ColorValue, select: fn(&mut Self) -> (&mut Color, &mut bool)) {
        let current = self.color;
        let (color, follows) = select(self);
        match value {
            ColorValue::Current => {
                *color = current;
                *follows = true;
            }
            ColorValue::Color(value) => {
                *color = value;
                *follows = false;
            }
        }
    }

    pub(super) fn set_background_color(&mut self, value: ColorValue) {
        self.set_color_value(value, |style| {
            (&mut style.background_color, &mut style.current_color.background)
        });
    }

    /// A background image with its `currentColor` stop mask, as
    /// [`parse_background_image_with_current_color`] returns it.
    pub(super) fn set_background_paint(&mut self, (paint, current): (BackgroundPaint, u64)) {
        self.background_paint = paint;
        self.current_color.gradient_stops = current;
        self.resolve_current_color();
    }

    /// What the `background` shorthand sets besides the color: the image
    /// and its stop mask, with size and repeat back at their initial values.
    pub(super) fn set_background_shorthand_paint(&mut self, paint: (BackgroundPaint, u64)) {
        self.set_background_paint(paint);
        self.background_size = BackgroundSize::default();
        self.background_repeat = BackgroundRepeat::default();
    }

    pub(super) fn set_outline_color(&mut self, value: ColorValue) {
        self.set_color_value(value, |style| {
            (&mut style.outline.color, &mut style.current_color.outline)
        });
    }

    pub(super) fn set_border_side_color(&mut self, side: BorderSide, value: ColorValue) {
        self.set_color_value(
            value,
            match side {
                BorderSide::Top => |style| {
                    (&mut style.border_color.top, &mut style.current_color.border_top)
                },
                BorderSide::Right => |style| {
                    (&mut style.border_color.right, &mut style.current_color.border_right)
                },
                BorderSide::Bottom => |style| {
                    (&mut style.border_color.bottom, &mut style.current_color.border_bottom)
                },
                BorderSide::Left => |style| {
                    (&mut style.border_color.left, &mut style.current_color.border_left)
                },
            },
        );
    }

    /// Sides in `top`, `right`, `bottom`, `left` order.
    pub(super) fn set_border_colors(&mut self, sides: [ColorValue; 4]) {
        for (side, value) in BorderSide::ALL.into_iter().zip(sides) {
            self.set_border_side_color(side, value);
        }
    }
}

/// `outline-color`: the whole value as a color, else the first color token.
pub(super) fn parse_outline_color(value: &str) -> ColorValue {
    parse_color_value(value)
        .or_else(|| shorthand_tokens(value).find_map(parse_color_value))
        .unwrap_or(ColorValue::TRANSPARENT)
}

#[cfg(test)]
pub(super) fn parse_border_color_shorthand(value: &str) -> Color {
    Color::from_css(value)
        .or_else(|| shorthand_tokens(value).find_map(Color::from_css))
        .unwrap_or(Color::TRANSPARENT)
}

/// `border-color: <color>{1,4}` in the CSS `top right bottom left` order.
/// Tokens that are not colors are skipped; with no color every side is
/// transparent.
pub(super) fn parse_border_colors(value: &str) -> [ColorValue; 4] {
    if let Some(color) = parse_color_value(value) {
        return [color; 4];
    }
    let mut colors = shorthand_tokens(value).filter_map(parse_color_value);
    let top = colors.next().unwrap_or(ColorValue::TRANSPARENT);
    let right = colors.next().unwrap_or(top);
    let bottom = colors.next().unwrap_or(top);
    let left = colors.next().unwrap_or(right);
    [top, right, bottom, left]
}

/// Whitespace-separated shorthand components, keeping functional notation
/// such as `color-mix(in srgb, #000 30%, transparent)` in one token.
fn shorthand_tokens(value: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0usize;
    let mut start = None;
    let mut tokens = Vec::new();
    for (index, ch) in value.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if ch.is_whitespace() && depth == 0 {
            if let Some(from) = start.take() {
                tokens.push(&value[from..index]);
            }
        } else if start.is_none() {
            start = Some(index);
        }
    }
    if let Some(from) = start {
        tokens.push(&value[from..]);
    }
    tokens.into_iter()
}

fn is_drawn_line_style(token: &str) -> bool {
    matches!(
        token,
        "solid" | "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset"
    )
}

/// The color a border shorthand sets. A shorthand that draws a line without
/// naming a color resets it to the initial `currentColor`, which is also how
/// the stylesheet parser serializes `1px solid currentColor`.
fn omitted_color_default(color: Option<ColorValue>, drawn: bool) -> Option<ColorValue> {
    color.or(drawn.then_some(ColorValue::Current))
}

pub(super) fn apply_border_shorthand(style: &mut ComputedStyle, value: &str) {
    if value.trim() == "none" {
        style.border_width = Edges::zero();
        style.set_border_colors([ColorValue::TRANSPARENT; 4]);
        return;
    }

    let mut color = None;
    let mut drawn = false;
    let mut border_style = None;
    for token in shorthand_tokens(value) {
        if token.ends_with("px") || token.starts_with("calc(") || token.parse::<f32>().is_ok() {
            style.border_width = Edges::all(parse_px(token));
        } else if let Some(parsed) = parse_color_value(token) {
            color = Some(parsed);
        } else if let Some(parsed_style) = parse_border_style(token) {
            border_style = Some(parsed_style);
            drawn |= parsed_style != BorderStyle::None;
        } else {
            drawn |= is_drawn_line_style(token);
        }
    }
    if let Some(parsed_style) = border_style {
        style.border_style = parsed_style;
    }
    if let Some(color) = omitted_color_default(color, drawn) {
        style.set_border_colors([color; 4]);
    }
}

/// One inset side as `(length, percentage)`: `50%` keeps its percentage for
/// layout to resolve against the containing block; any other value is a
/// length.
pub(super) fn parse_inset(value: &str) -> (Option<f32>, Option<f32>) {
    let value = value.trim();
    match value.strip_suffix('%') {
        Some(percent) => (
            Some(0.0),
            Some(percent.trim().parse::<f32>().unwrap_or(0.0)),
        ),
        None => (Some(parse_px(value)), None),
    }
}

/// `inset: <top> [<right> [<bottom> [<left>]]]`, each side as [`parse_inset`].
pub(super) fn parse_inset_shorthand(value: &str) -> [(Option<f32>, Option<f32>); 4] {
    let sides: Vec<_> = shorthand_tokens(value).map(parse_inset).collect();
    let side = |index: usize| sides.get(index).copied();
    let top = side(0).unwrap_or((Some(0.0), None));
    let right = side(1).unwrap_or(top);
    let bottom = side(2).unwrap_or(top);
    let left = side(3).unwrap_or(right);
    [top, right, bottom, left]
}

/// A side of the border box addressed by `border-<side>` or
/// `border-<side>-color`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BorderSide {
    Top,
    Right,
    Bottom,
    Left,
}

impl BorderSide {
    const ALL: [Self; 4] = [Self::Top, Self::Right, Self::Bottom, Self::Left];

    pub(super) fn from_shorthand(property: &str) -> Option<Self> {
        match property {
            "border-top" => Some(Self::Top),
            "border-right" => Some(Self::Right),
            "border-bottom" => Some(Self::Bottom),
            "border-left" => Some(Self::Left),
            _ => None,
        }
    }

    pub(super) fn from_color_property(property: &str) -> Option<Self> {
        match property {
            "border-top-color" => Some(Self::Top),
            "border-right-color" => Some(Self::Right),
            "border-bottom-color" => Some(Self::Bottom),
            "border-left-color" => Some(Self::Left),
            _ => None,
        }
    }

    fn width_mut(self, edges: &mut Edges) -> &mut f32 {
        match self {
            Self::Top => &mut edges.top,
            Self::Right => &mut edges.right,
            Self::Bottom => &mut edges.bottom,
            Self::Left => &mut edges.left,
        }
    }

}

/// `border-<side>: [<width>] [<style>] [<color>]`. Only that side's width
/// and color change.
pub(super) fn apply_border_side_shorthand(style: &mut ComputedStyle, side: BorderSide, value: &str) {
    if matches!(value.trim(), "none" | "hidden") {
        *side.width_mut(&mut style.border_width) = 0.0;
        return;
    }
    let mut color = None;
    let mut drawn = false;
    for token in shorthand_tokens(value) {
        if token.ends_with("px") || token.parse::<f32>().is_ok() {
            *side.width_mut(&mut style.border_width) = parse_px(token);
        } else if let Some(parsed) = parse_color_value(token) {
            color = Some(parsed);
        } else {
            drawn |= is_drawn_line_style(token);
        }
    }
    if let Some(color) = omitted_color_default(color, drawn) {
        style.set_border_side_color(side, color);
    }
}

/// `outline: [<width>] [<style>] [<color>]` in any order. `none` and
/// `hidden` remove the ring; every other style draws it solid.
pub(super) fn apply_outline_shorthand(style: &mut ComputedStyle, value: &str) {
    style.outline.width = 3.0;
    style.set_outline_color(ColorValue::Current);
    for token in shorthand_tokens(value) {
        if token == "none" || token == "hidden" {
            style.outline.width = 0.0;
        } else if token.ends_with("px") || token.parse::<f32>().is_ok() {
            style.outline.width = parse_px(token).max(0.0);
        } else if let Some(color) = parse_color_value(token) {
            style.set_outline_color(color);
        }
    }
}

pub(super) fn apply_outline_style(style: &mut ComputedStyle, value: &str) {
    if matches!(value.trim(), "none" | "hidden") {
        style.outline.width = 0.0;
    } else if style.outline.width <= 0.0 {
        style.outline.width = 3.0;
    }
}

pub(super) fn apply_flex_shorthand(style: &mut ComputedStyle, value: &str) {
    let mut parts = value.split_whitespace();
    let (Some(grow), Some(shrink), Some(basis)) = (parts.next(), parts.next(), parts.next()) else {
        return;
    };
    if let Ok(grow) = grow.parse::<f32>() {
        style.flex_grow = grow;
    }
    if let Ok(shrink) = shrink.parse::<f32>() {
        style.flex_shrink = shrink;
    }
    style.flex_basis = parse_dimension(basis);
}

pub(super) fn apply_font_shorthand(style: &mut ComputedStyle, value: &str) {
    let mut family_parts = Vec::new();
    let mut saw_size = false;

    for token in value.split_whitespace() {
        if token == "italic" || token == "oblique" {
            style.font_style = FontStyle::Italic;
        } else if token == "normal" {
            style.font_style = FontStyle::Normal;
        } else if let Ok(weight) = token.parse::<u16>() {
            style.font_weight = weight;
        } else if token.contains("px") {
            let mut size_parts = token.split('/');
            if let Some(size) = size_parts.next() {
                style.font_size = parse_px(size);
                saw_size = true;
            }
            if let Some(line_height) = size_parts.next() {
                style.line_height = parse_px(line_height);
            }
        } else if saw_size {
            family_parts.push(token.trim_matches('"').trim_matches('\''));
        }
    }

    if !family_parts.is_empty() {
        style.font_family = family_parts.join(" ").into();
    }
}

pub(super) fn parse_overflow_shorthand(value: &str) -> (Overflow, Overflow) {
    let mut parts = value.split_whitespace();
    match (parts.next(), parts.next()) {
        (Some(one), None) => {
            let overflow = parse_overflow(one);
            (overflow, overflow)
        }
        (Some(x), Some(y)) => (parse_overflow(x), parse_overflow(y)),
        (None, _) => (Overflow::Visible, Overflow::Visible),
    }
}

pub(super) fn parse_overflow(value: &str) -> Overflow {
    match value.trim() {
        "hidden" => Overflow::Hidden,
        "auto" => Overflow::Auto,
        "scroll" => Overflow::Scroll,
        _ => Overflow::Visible,
    }
}

pub(super) fn parse_transition_properties(value: &str) -> TransitionProperties {
    value
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .fold(TransitionProperties::none(), |properties, property| {
            properties.union(TransitionProperties::of_property(property))
        })
}

/// An empty list is an authored `none`.
pub(super) fn parse_transition_property_list(value: &str) -> Vec<TransitionProperties> {
    if value.trim() == "none" {
        return Vec::new();
    }
    let properties = split_paren_aware(value, ',')
        .iter()
        .map(|item| parse_transition_properties(item.trim()))
        .collect::<Vec<_>>();
    if properties.is_empty() {
        vec![TransitionProperties::none()]
    } else {
        properties
    }
}

pub(super) fn first_comma_item(value: &str) -> &str {
    let mut depth: i32 = 0;
    let mut split_at = value.len();
    for (idx, ch) in value.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = (depth - 1).max(0),
            ',' if depth == 0 => {
                split_at = idx;
                break;
            }
            _ => {}
        }
    }
    value[..split_at].trim()
}

pub(super) fn parse_first_time_ms(value: &str) -> u32 {
    parse_time_ms(first_comma_item(value))
}

pub(super) fn parse_transition_time_list(value: &str) -> Vec<u32> {
    let times = split_paren_aware(value, ',')
        .iter()
        .map(|item| parse_time_ms(item.trim()))
        .collect::<Vec<_>>();
    if times.is_empty() { vec![0] } else { times }
}

pub(super) fn parse_transition_easing_list(value: &str) -> Vec<TransitionEasing> {
    let easings = split_paren_aware(value, ',')
        .iter()
        .map(|item| parse_easing_keyword(item.trim()))
        .collect::<Vec<_>>();
    if easings.is_empty() {
        vec![TransitionEasing::EaseOut]
    } else {
        easings
    }
}

fn update_transition_longhands(
    style: &mut ComputedStyle,
    update: impl FnOnce(&mut TransitionLonghands),
) {
    let source = std::sync::Arc::make_mut(style.transition_longhands.get_or_insert_default());
    update(source);
    style.transitions = source.resolve().into();
}

pub(super) fn apply_transition_property_longhand(style: &mut ComputedStyle, value: &str) {
    update_transition_longhands(style, |source| {
        source.properties = Some(parse_transition_property_list(value));
    });
}

pub(super) fn apply_transition_duration_longhand(style: &mut ComputedStyle, value: &str) {
    update_transition_longhands(style, |source| {
        source.durations_ms = Some(parse_transition_time_list(value));
    });
}

pub(super) fn apply_transition_delay_longhand(style: &mut ComputedStyle, value: &str) {
    update_transition_longhands(style, |source| {
        source.delays_ms = Some(parse_transition_time_list(value));
    });
}

pub(super) fn apply_transition_timing_function_longhand(style: &mut ComputedStyle, value: &str) {
    update_transition_longhands(style, |source| {
        source.easings = Some(parse_transition_easing_list(value));
    });
}

pub(super) fn apply_transition_shorthand(style: &mut ComputedStyle, value: &str) {
    let parsed = parse_transition_shorthand(value);
    style.transition_longhands = Some(parsed.source);
    style.transitions = parsed.entries;
}

pub(super) fn split_paren_aware(value: &str, delim: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth: i32 = 0;
    let mut buf = String::new();
    for ch in value.chars() {
        match ch {
            '(' => {
                depth += 1;
                buf.push(ch);
            }
            ')' => {
                depth = (depth - 1).max(0);
                buf.push(ch);
            }
            c if c == delim && depth == 0 => {
                out.push(std::mem::take(&mut buf));
            }
            _ => buf.push(ch),
        }
    }
    if !buf.is_empty() {
        out.push(buf);
    }
    out
}

pub(super) fn parse_easing_keyword(value: &str) -> TransitionEasing {
    mesh_core_component::style::parse_easing(value).unwrap_or(TransitionEasing::EaseOut)
}

/// True for any token that names an easing function — keyword, `cubic-bezier()`,
/// `steps()`, or the `step-start`/`step-end` shorthands.
fn is_easing_token(token: &str) -> bool {
    matches!(
        token,
        "linear" | "ease" | "ease-in" | "ease-out" | "ease-in-out" | "step-start" | "step-end"
    ) || token.starts_with("cubic-bezier(")
        || token.starts_with("steps(")
        || token.starts_with("spring(")
}

pub(super) fn looks_like_time(token: &str) -> bool {
    if let Some(rest) = token.strip_suffix("ms") {
        rest.trim().parse::<f32>().is_ok()
    } else if let Some(rest) = token.strip_suffix('s') {
        rest.trim().parse::<f32>().is_ok()
    } else {
        token.trim().parse::<f32>().is_ok()
    }
}

#[derive(Clone)]
struct TransitionShorthand {
    entries: std::sync::Arc<[TransitionStyle]>,
    source: std::sync::Arc<TransitionLonghands>,
}

fn parse_transition_shorthand(value: &str) -> TransitionShorthand {
    use crate::lru::ByteLruCache;
    use std::cell::RefCell;
    use std::sync::Arc;

    thread_local! {
        static CACHE: RefCell<ByteLruCache<Arc<str>, TransitionShorthand>> =
            RefCell::new(ByteLruCache::new(256, 256 * 1024));
    }

    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(parsed) = cache.get(value) {
            return parsed.clone();
        }
        let entries = parse_transition_shorthand_uncached(value);
        let mut source = TransitionLonghands::from_shorthand(&entries);
        if value.trim() == "none" {
            source.properties = Some(Vec::new());
        }
        // Each entry is retained both as a resolved transition and as its
        // four independent longhands for subsequent cascade overrides.
        let per_entry = size_of::<TransitionStyle>()
            + size_of::<TransitionProperties>()
            + size_of::<TransitionEasing>()
            + 2 * size_of::<u32>();
        let weight = value.len() + size_of::<TransitionLonghands>() + entries.len() * per_entry;
        let parsed = TransitionShorthand {
            entries: entries.into(),
            source: Arc::new(source),
        };
        if weight <= cache.max_bytes() {
            cache.insert(Arc::from(value), parsed.clone(), weight);
        }
        parsed
    })
}

fn parse_transition_item(item: &str) -> TransitionStyle {
    let mut properties = TransitionProperties::none();
    let mut duration_ms = 0u32;
    let mut delay_ms = 0u32;
    let mut easing = TransitionEasing::EaseOut;
    let mut time_count = 0;

    for token in split_paren_aware(item, ' ')
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        if looks_like_time(token) {
            let ms = parse_time_ms(token);
            if time_count == 0 {
                duration_ms = ms;
            } else if time_count == 1 {
                delay_ms = ms;
            }
            time_count += 1;
            continue;
        }
        if is_easing_token(token) {
            easing = parse_easing_keyword(token);
            continue;
        }
        properties = properties.union(TransitionProperties::of_property(token));
    }

    TransitionStyle {
        duration_ms,
        delay_ms,
        easing,
        properties,
    }
}

fn parse_transition_shorthand_uncached(value: &str) -> Vec<TransitionStyle> {
    let items: Vec<TransitionStyle> = split_paren_aware(value, ',')
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|item| parse_transition_item(item))
        .collect();

    if items.is_empty() {
        vec![TransitionStyle::default()]
    } else {
        items
    }
}

pub(super) fn first_animation_mut(
    animations: &mut std::sync::Arc<[AnimationStyle]>,
) -> &mut AnimationStyle {
    if animations.is_empty() {
        *animations = std::sync::Arc::from([AnimationStyle::default()]);
    }
    &mut std::sync::Arc::make_mut(animations)[0]
}

pub(super) fn parse_animation_name(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value == "none" {
        None
    } else {
        Some(value.to_string())
    }
}

pub(super) fn parse_animation_iteration_count(value: &str) -> AnimationIterationCount {
    let value = value.trim();
    if value == "infinite" {
        AnimationIterationCount::Infinite
    } else {
        AnimationIterationCount::Number(value.parse::<u32>().unwrap_or(1))
    }
}

pub(super) fn parse_animation_direction(value: &str) -> AnimationDirection {
    match value.trim() {
        "reverse" => AnimationDirection::Reverse,
        "alternate" => AnimationDirection::Alternate,
        "alternate-reverse" => AnimationDirection::AlternateReverse,
        _ => AnimationDirection::Normal,
    }
}

pub(super) fn parse_animation_fill_mode(value: &str) -> AnimationFillMode {
    match value.trim() {
        "forwards" => AnimationFillMode::Forwards,
        "backwards" => AnimationFillMode::Backwards,
        "both" => AnimationFillMode::Both,
        _ => AnimationFillMode::None,
    }
}

pub(super) fn parse_animation_play_state(value: &str) -> AnimationPlayState {
    match value.trim() {
        "paused" => AnimationPlayState::Paused,
        _ => AnimationPlayState::Running,
    }
}

/// Theme duration tokens are unitless millisecond counts, so a bare number is
/// the duration when the item gives no explicit time and either exceeds any
/// plausible repeat count or precedes another number. `spin 2` still repeats.
fn unitless_duration_index(tokens: &[&str]) -> Option<usize> {
    const LARGEST_REPEAT_COUNT: f32 = 50.0;
    if tokens.iter().any(|token| looks_like_explicit_time(token)) {
        return None;
    }
    let mut numbers = tokens
        .iter()
        .enumerate()
        .filter_map(|(index, token)| Some((index, token.parse::<f32>().ok()?)));
    let (index, first) = numbers.next()?;
    (first > LARGEST_REPEAT_COUNT || numbers.next().is_some()).then_some(index)
}

fn parse_animation_item(item: &str) -> AnimationStyle {
    let mut animation = AnimationStyle::default();
    let mut time_count = 0;
    let tokens = split_paren_aware(item, ' ');
    let tokens: Vec<&str> = tokens
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let unitless_duration = unitless_duration_index(&tokens);

    for (index, token) in tokens.into_iter().enumerate() {
        if looks_like_explicit_time(token) || unitless_duration == Some(index) {
            let ms = parse_time_ms(token);
            if time_count == 0 {
                animation.duration_ms = ms;
            } else {
                animation.delay_ms = ms;
            }
            time_count += 1;
        } else if is_easing_token(token) {
            animation.easing = parse_easing_keyword(token);
        } else if token == "infinite" || token.parse::<u32>().is_ok() {
            animation.iteration_count = parse_animation_iteration_count(token);
        } else if matches!(
            token,
            "normal" | "reverse" | "alternate" | "alternate-reverse"
        ) {
            animation.direction = parse_animation_direction(token);
        } else if matches!(token, "none" | "forwards" | "backwards" | "both") {
            animation.fill_mode = parse_animation_fill_mode(token);
        } else if matches!(token, "running" | "paused") {
            animation.play_state = parse_animation_play_state(token);
        } else {
            animation.name = parse_animation_name(token);
        }
    }

    animation
}

pub fn parse_animation_shorthand(value: &str) -> Vec<AnimationStyle> {
    let items: Vec<AnimationStyle> = split_paren_aware(value, ',')
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|item| parse_animation_item(item))
        .collect();

    if items.is_empty() {
        vec![AnimationStyle::default()]
    } else {
        items
    }
}

pub(super) fn parse_transform_origin(value: &str) -> TransformOrigin {
    let parse_axis = |s: &str| -> TransformOriginValue {
        match s {
            "left" | "top" => TransformOriginValue::Percent(0.0),
            "right" | "bottom" => TransformOriginValue::Percent(100.0),
            "center" => TransformOriginValue::Percent(50.0),
            _ if s.ends_with('%') => {
                let v = s.trim_end_matches('%').parse::<f32>().unwrap_or(50.0);
                TransformOriginValue::Percent(v)
            }
            _ => TransformOriginValue::Px(parse_px(s)),
        }
    };

    let mut parts = value.split_whitespace();
    match (parts.next(), parts.next()) {
        (None, _) => TransformOrigin::default(),
        (Some(one), None) => {
            let x = parse_axis(one);
            let y = TransformOriginValue::Percent(50.0);
            TransformOrigin { x, y }
        }
        (Some(x_str), Some(y_str)) => {
            let x = parse_axis(x_str);
            let y = parse_axis(y_str);
            TransformOrigin { x, y }
        }
    }
}

fn looks_like_explicit_time(token: &str) -> bool {
    let token = token.trim();
    token
        .strip_suffix("ms")
        .is_some_and(|rest| rest.trim().parse::<f32>().is_ok())
        || token
            .strip_suffix('s')
            .is_some_and(|rest| rest.trim().parse::<f32>().is_ok())
}

pub(super) fn parse_time_ms(value: &str) -> u32 {
    let raw = value.trim();
    if let Some(ms) = raw.strip_suffix("ms") {
        return ms.trim().parse::<f32>().unwrap_or(0.0).max(0.0).round() as u32;
    }
    if let Some(seconds) = raw.strip_suffix('s') {
        return (seconds.trim().parse::<f32>().unwrap_or(0.0).max(0.0) * 1000.0).round() as u32;
    }
    raw.parse::<f32>()
        .ok()
        .map(|v| v.max(0.0).round() as u32)
        .unwrap_or(0)
}

pub(super) fn parse_border_style(value: &str) -> Option<BorderStyle> {
    match value.trim() {
        "solid" => Some(BorderStyle::Solid),
        "dashed" => Some(BorderStyle::Dashed),
        "dotted" => Some(BorderStyle::Dotted),
        "none" => Some(BorderStyle::None),
        _ => None,
    }
}

pub(super) fn parse_object_fit(value: &str) -> Option<ObjectFit> {
    match value.trim() {
        "fill" => Some(ObjectFit::Fill),
        "contain" => Some(ObjectFit::Contain),
        "cover" => Some(ObjectFit::Cover),
        "none" => Some(ObjectFit::None),
        "scale-down" => Some(ObjectFit::ScaleDown),
        _ => None,
    }
}

pub(super) fn parse_px(s: &str) -> f32 {
    let trimmed = s.trim();
    if let Some(inner) = trimmed
        .strip_prefix("calc(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return eval_calc_px(inner).unwrap_or(0.0);
    }
    trim_px_suffix(trimmed).parse().unwrap_or(0.0)
}

fn eval_calc_px(expr: &str) -> Option<f32> {
    let mut tokens = Vec::new();
    let mut chars = expr.char_indices().peekable();
    while let Some(&(idx, ch)) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if matches!(ch, '+' | '-' | '*' | '/' | '(' | ')') {
            tokens.push(&expr[idx..idx + ch.len_utf8()]);
            chars.next();
            continue;
        }
        let start = idx;
        let mut end = idx;
        while let Some(&(next_idx, next_ch)) = chars.peek() {
            if next_ch.is_whitespace() || matches!(next_ch, '+' | '*' | '/' | '(' | ')') {
                break;
            }
            if next_ch == '-' && next_idx > start {
                break;
            }
            end = next_idx + next_ch.len_utf8();
            chars.next();
        }
        tokens.push(&expr[start..end]);
    }
    let mut pos = 0;
    let value = eval_calc_add_sub(&tokens, &mut pos)?;
    (pos == tokens.len() && value.is_finite()).then_some(value)
}

fn eval_calc_add_sub(tokens: &[&str], pos: &mut usize) -> Option<f32> {
    let mut lhs = eval_calc_mul_div(tokens, pos)?;
    while let Some(&op) = tokens.get(*pos) {
        match op {
            "+" => {
                *pos += 1;
                lhs += eval_calc_mul_div(tokens, pos)?;
            }
            "-" => {
                *pos += 1;
                lhs -= eval_calc_mul_div(tokens, pos)?;
            }
            _ => break,
        }
    }
    Some(lhs)
}

fn eval_calc_mul_div(tokens: &[&str], pos: &mut usize) -> Option<f32> {
    let mut lhs = eval_calc_primary(tokens, pos)?;
    while let Some(&op) = tokens.get(*pos) {
        match op {
            "*" => {
                *pos += 1;
                lhs *= eval_calc_primary(tokens, pos)?;
            }
            "/" => {
                *pos += 1;
                let rhs = eval_calc_primary(tokens, pos)?;
                if rhs == 0.0 {
                    return None;
                }
                lhs /= rhs;
            }
            _ => break,
        }
    }
    Some(lhs)
}

fn eval_calc_primary(tokens: &[&str], pos: &mut usize) -> Option<f32> {
    let token = *tokens.get(*pos)?;
    if token == "(" {
        *pos += 1;
        let value = eval_calc_add_sub(tokens, pos)?;
        if tokens.get(*pos).copied() != Some(")") {
            return None;
        }
        *pos += 1;
        return Some(value);
    }
    if token == "-" {
        *pos += 1;
        return Some(-eval_calc_primary(tokens, pos)?);
    }
    if token == "+" {
        *pos += 1;
        return eval_calc_primary(tokens, pos);
    }
    *pos += 1;
    trim_px_suffix(token).parse::<f32>().ok()
}

/// `str::trim_end_matches("px")` builds a two-way substring searcher for a
/// two-byte suffix; on style values this runs once per declaration per node.
/// Repeated `strip_suffix` keeps the identical semantics without the searcher.
pub(super) fn trim_px_suffix(value: &str) -> &str {
    let mut value = value;
    while let Some(stripped) = value.strip_suffix("px") {
        value = stripped;
    }
    value
}

pub(super) fn parse_filter(value: &str) -> VisualFilter {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed == "none" {
        return VisualFilter::NONE;
    }
    let Some(inner) = trimmed
        .strip_prefix("blur(")
        .and_then(|rest| rest.strip_suffix(')'))
    else {
        return VisualFilter::NONE;
    };
    VisualFilter::blur(parse_px(inner).max(0.0))
}

/// `backdrop-filter`: a space-separated list of `blur(<px>)`,
/// `refract(<depth> [<edge>] [circle | squircle])`, `dispersion(<px>)`,
/// `grain(<opacity>)`, `reflection(<amount>)`, `saturate(<amount>)` and
/// `brightness(<amount>)`; the last two take a number or a percentage. An
/// unknown function rejects the whole value, like an invalid `filter`.
/// Largest `saturate()` or `brightness()` amount; larger values clamp.
const MAX_BACKDROP_TONE: f32 = 8.0;

pub fn parse_backdrop_filter(value: &str) -> VisualFilter {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed == "none" {
        return VisualFilter::NONE;
    }
    let mut filter = VisualFilter::NONE;
    let mut rest = trimmed;
    while !rest.is_empty() {
        let Some(open) = rest.find('(') else {
            return VisualFilter::NONE;
        };
        let Some(close) = rest[open..].find(')').map(|close| open + close) else {
            return VisualFilter::NONE;
        };
        let name = rest[..open].trim();
        let mut words: Vec<&str> = rest[open + 1..close]
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|arg| !arg.is_empty())
            .collect();
        if name == "refract" {
            match words.last() {
                Some(&"circle") => filter.refract_curve = VisualFilter::CIRCLE,
                Some(&"squircle") => filter.refract_curve = VisualFilter::SQUIRCLE,
                _ => {}
            }
            if matches!(words.last(), Some(&("circle" | "squircle"))) {
                words.pop();
            }
        }
        let args: Vec<f32> = words.into_iter().map(parse_px).collect();
        match (name, args.as_slice()) {
            ("blur", [radius]) => filter.blur_radius = radius.max(0.0),
            ("refract", [depth]) => {
                filter.refract = true;
                filter.refract_depth = *depth;
                filter.refract_edge = depth.abs().max(1.0);
            }
            ("refract", [depth, edge]) => {
                filter.refract = true;
                filter.refract_depth = *depth;
                filter.refract_edge = edge.max(0.0);
            }
            ("dispersion", [amount]) => filter.dispersion = amount.max(0.0),
            ("grain" | "reflection", [_]) => {
                let Ok(amount) = rest[open + 1..close].trim().parse::<f32>() else {
                    return VisualFilter::NONE;
                };
                if !amount.is_finite() {
                    return VisualFilter::NONE;
                }
                if name == "grain" {
                    filter.grain = amount.clamp(0.0, 1.0);
                } else {
                    filter.reflection = amount.clamp(0.0, 1.0);
                }
            }
            ("saturate" | "brightness", [_]) => {
                let raw = rest[open + 1..close].trim();
                let amount = match raw.strip_suffix('%') {
                    Some(percent) => percent.trim().parse::<f32>().map(|value| value / 100.0),
                    None => raw.parse::<f32>(),
                };
                let Ok(amount) = amount else {
                    return VisualFilter::NONE;
                };
                if !amount.is_finite() || amount < 0.0 {
                    return VisualFilter::NONE;
                }
                let amount = amount.min(MAX_BACKDROP_TONE);
                if name == "saturate" {
                    filter.saturate = Some(amount);
                } else {
                    filter.brightness = Some(amount);
                }
            }
            _ => return VisualFilter::NONE,
        }
        rest = rest[close + 1..].trim_start();
    }
    filter
}

pub fn parse_background_image(value: &str) -> BackgroundPaint {
    parse_background_image_with_current_color(value).0
}

/// [`parse_background_image`], with bit `i` of the mask set when gradient
/// stop `i` is `currentColor`; such a stop is transparent until
/// [`ComputedStyle::resolve_current_color`] runs.
pub fn parse_background_image_with_current_color(value: &str) -> (BackgroundPaint, u64) {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed == "none" {
        return (BackgroundPaint::None, 0);
    }

    if let Some(path) = parse_background_url(trimmed) {
        return (BackgroundPaint::Image(StyleImageSource { path }), 0);
    }

    if let Some((paint, mask)) = parse_solid_background_image(trimmed) {
        return (paint, mask);
    }

    parse_linear_gradient(trimmed)
        .or_else(|| parse_radial_gradient(trimmed))
        .unwrap_or((BackgroundPaint::None, 0))
}

pub(super) fn is_supported_background_image(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.is_empty()
        || trimmed == "none"
        || parse_background_url(trimmed).is_some()
        || parse_solid_background_image(trimmed).is_some()
        || parse_linear_gradient(trimmed).is_some()
        || parse_radial_gradient(trimmed).is_some()
}

fn parse_solid_background_image(value: &str) -> Option<(BackgroundPaint, u64)> {
    let inner = value
        .strip_prefix("image(")
        .and_then(|rest| rest.strip_suffix(')'))
        .map(str::trim)
        .unwrap_or(value);
    let (color, mask) = match parse_color_value(inner)? {
        ColorValue::Color(color) => (color, 0),
        ColorValue::Current => (Color::TRANSPARENT, 0b11),
    };
    Some((
        BackgroundPaint::LinearGradient(StyleLinearGradient {
            from: color,
            to: color,
        }),
        mask,
    ))
}

fn parse_background_url(value: &str) -> Option<String> {
    let inner = value
        .strip_prefix("url(")
        .and_then(|rest| rest.strip_suffix(')'))?
        .trim();
    let path = inner
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .or_else(|| {
            inner
                .strip_prefix('\'')
                .and_then(|rest| rest.strip_suffix('\''))
        })
        .unwrap_or(inner)
        .trim();

    if path.is_empty()
        || (path.starts_with('/')
            && !mesh_core_files::is_resolved_asset_path(std::path::Path::new(path)))
        || path.contains("://")
        || path.starts_with("data:")
        || path.starts_with('#')
    {
        return None;
    }

    Some(path.to_string())
}

fn split_paint_list(value: &str) -> Option<Vec<String>> {
    let mut depth = 0usize;
    for ch in value.chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.checked_sub(1)?,
            _ => {}
        }
    }
    if depth != 0 || value.trim_end().ends_with(',') {
        return None;
    }
    let parts = split_paren_aware(value, ',');
    (!parts.is_empty() && parts.iter().all(|part| !part.trim().is_empty())).then_some(parts)
}

/// The plain evenly spaced `to bottom` forms keep the dedicated legacy
/// variants so existing themes keep their render path; an angle, another
/// direction, or any authored stop position lowers to `BackgroundPaint::Gradient`.
fn parse_linear_gradient(value: &str) -> Option<(BackgroundPaint, u64)> {
    let inner = value
        .strip_prefix("linear-gradient(")
        .and_then(|rest| rest.strip_suffix(')'))?;
    let parts = split_paint_list(inner)?;
    let mut parts = parts.iter().map(|part| part.trim()).collect::<Vec<_>>();
    let method = take_gradient_interpolation(&mut parts)?;
    let (angle_degrees, stop_parts, plain_vertical) = match parts.first() {
        Some(first) => match parse_linear_direction(first) {
            Some(GradientDirection::ToBottom) => (180.0, &parts[1..], true),
            Some(GradientDirection::Angle(degrees)) => (degrees, &parts[1..], false),
            None => (180.0, parts.as_slice(), true),
        },
        None => return None,
    };
    if stop_parts.len() < 2 {
        return None;
    }
    let (colors, authored, current) = parse_gradient_stops(stop_parts)?;
    if plain_vertical
        && method == ColorInterpolation::Auto
        && authored.iter().all(Option::is_none)
    {
        let paint = if colors.len() == 2 {
            BackgroundPaint::LinearGradient(StyleLinearGradient {
                from: colors[0],
                to: colors[1],
            })
        } else {
            BackgroundPaint::MultiStopLinearGradient(colors)
        };
        return Some((paint, current));
    }
    let paint = BackgroundPaint::Gradient(StyleGradient::new(
        GradientGeometry::Linear { angle_degrees },
        resolve_gradient_stops(colors, authored),
        method,
    ));
    Some((paint, current))
}

/// `mask-image`: `none` (outer `Some(None)`) or one linear or radial gradient
/// whose stops may be positioned by percentage, length or
/// `calc(<percentage> ± <length>)`. Anything else is `None`.
pub fn parse_mask_image(value: &str) -> Option<Option<MaskImage>> {
    let value = value.trim();
    if value == "none" {
        return Some(None);
    }
    let (kind, inner) = value.strip_suffix(')')?.split_once('(')?;
    let parts = split_paint_list(inner)?;
    let parts = parts.iter().map(|part| part.trim()).collect::<Vec<_>>();
    let (geometry, stop_parts) = match kind {
        "linear-gradient" => {
            let (angle_degrees, stops) = match parse_linear_direction(parts.first()?) {
                Some(GradientDirection::ToBottom) => (180.0, &parts[1..]),
                Some(GradientDirection::Angle(degrees)) => (degrees, &parts[1..]),
                None => (180.0, parts.as_slice()),
            };
            (GradientGeometry::Linear { angle_degrees }, stops)
        }
        "radial-gradient" => radial_geometry(&parts)?,
        _ => return None,
    };
    let stops = stop_parts
        .iter()
        .map(|part| parse_mask_stops(part))
        .collect::<Option<Vec<_>>>()?
        .concat();
    if stops.len() < 2 {
        return None;
    }
    Some(Some(MaskImage { geometry, stops }))
}

/// A color with up to two positions; two positions are two stops of that
/// color (the form the stylesheet lowering writes for adjacent equal stops).
fn parse_mask_stops(part: &str) -> Option<Vec<MaskStop>> {
    let tokens = split_paren_aware(part, ' ')
        .into_iter()
        .filter(|token| !token.trim().is_empty())
        .collect::<Vec<_>>();
    let (color, positions) = tokens.split_first()?;
    let color = Color::from_css(color.trim())?;
    match positions {
        [] => Some(vec![MaskStop {
            color,
            position: None,
        }]),
        [_] | [_, _] => positions
            .iter()
            .map(|position| {
                Some(MaskStop {
                    color,
                    position: Some(parse_mask_stop_position(position.trim())?),
                })
            })
            .collect(),
        _ => None,
    }
}

fn parse_mask_stop_position(token: &str) -> Option<MaskStopPosition> {
    if let Some(inner) = token
        .strip_prefix("calc(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let mut position = MaskStopPosition {
            fraction: 0.0,
            px: 0.0,
        };
        let mut sign = 1.0;
        let mut expect_term = true;
        for token in inner.split_whitespace() {
            match token {
                "+" | "-" if !expect_term => {
                    sign = if token == "-" { -1.0 } else { 1.0 };
                    expect_term = true;
                }
                _ if expect_term => {
                    let term = parse_mask_stop_position(token)?;
                    position.fraction += sign * term.fraction;
                    position.px += sign * term.px;
                    expect_term = false;
                }
                _ => return None,
            }
        }
        return (!expect_term).then_some(position);
    }
    let (number, fraction) = if let Some(number) = token.strip_suffix('%') {
        (number, true)
    } else if let Some(number) = token.strip_suffix("px") {
        (number, false)
    } else if token == "0" {
        (token, false)
    } else {
        return None;
    };
    let value = number.trim().parse::<f32>().ok().filter(|v| v.is_finite())?;
    Some(if fraction {
        MaskStopPosition {
            fraction: value / 100.0,
            px: 0.0,
        }
    } else {
        MaskStopPosition {
            fraction: 0.0,
            px: value,
        }
    })
}

fn radial_geometry<'a>(parts: &'a [&'a str]) -> Option<(GradientGeometry, &'a [&'a str])> {
    let (shape, extent, center, stop_parts) = match parts.first() {
        Some(first) => match parse_radial_prelude(first) {
            Some(prelude) => (
                prelude.shape,
                prelude.extent,
                prelude.center,
                &parts[1..],
            ),
            None => (
                RadialShape::Ellipse,
                RadialExtent::FarthestCorner,
                (0.5, 0.5),
                parts,
            ),
        },
        None => return None,
    };
    Some((GradientGeometry::Radial { shape, extent, center }, stop_parts))
}

fn parse_radial_gradient(value: &str) -> Option<(BackgroundPaint, u64)> {
    let inner = value
        .strip_prefix("radial-gradient(")
        .and_then(|rest| rest.strip_suffix(')'))?;
    let parts = split_paint_list(inner)?;
    let mut parts = parts.iter().map(|part| part.trim()).collect::<Vec<_>>();
    let method = take_gradient_interpolation(&mut parts)?;
    let (geometry, stop_parts) = radial_geometry(&parts)?;
    if stop_parts.len() < 2 {
        return None;
    }
    let (colors, authored, current) = parse_gradient_stops(stop_parts)?;
    let paint = BackgroundPaint::Gradient(StyleGradient::new(
        geometry,
        resolve_gradient_stops(colors, authored),
        method,
    ));
    Some((paint, current))
}

/// Remove `in <space> [<hue> hue]` from a gradient's first part, where CSS
/// allows it before or after the direction or shape. `None` when the method
/// is malformed; `Auto` when there is none.
fn take_gradient_interpolation(parts: &mut Vec<&str>) -> Option<ColorInterpolation> {
    let Some(first) = parts.first().copied() else {
        return Some(ColorInterpolation::Auto);
    };
    let start = if first.starts_with("in ") {
        0
    } else if let Some(index) = first.find(" in ") {
        index + 1
    } else {
        return Some(ColorInterpolation::Auto);
    };
    let (before, clause) = (first[..start].trim(), &first[start..]);
    let tokens = clause.split_whitespace().collect::<Vec<_>>();
    let length = if tokens.get(3) == Some(&"hue") { 4 } else { 2 };
    let method = ColorInterpolation::from_css(&tokens.get(..length)?.join(" "))?;
    if tokens.len() == length {
        if before.is_empty() {
            parts.remove(0);
        } else {
            parts[0] = before;
        }
        return Some(method);
    }
    if !before.is_empty() {
        return None;
    }
    let mut rest = clause;
    for token in &tokens[..length] {
        rest = rest.trim_start().strip_prefix(token)?;
    }
    parts[0] = rest.trim();
    Some(method)
}

enum GradientDirection {
    ToBottom,
    Angle(f32),
}

fn parse_linear_direction(token: &str) -> Option<GradientDirection> {
    match token.trim() {
        "to bottom" => Some(GradientDirection::ToBottom),
        "to top" => Some(GradientDirection::Angle(0.0)),
        "to right" => Some(GradientDirection::Angle(90.0)),
        "to left" => Some(GradientDirection::Angle(270.0)),
        "to top right" | "to right top" => Some(GradientDirection::Angle(45.0)),
        "to bottom right" | "to right bottom" => Some(GradientDirection::Angle(135.0)),
        "to bottom left" | "to left bottom" => Some(GradientDirection::Angle(225.0)),
        "to top left" | "to left top" => Some(GradientDirection::Angle(315.0)),
        _ => {
            let degrees = token
                .strip_suffix("deg")
                .and_then(|rest| rest.trim().parse::<f32>().ok())
                .or_else(|| {
                    token
                        .strip_suffix("turn")
                        .and_then(|rest| rest.trim().parse::<f32>().ok())
                        .map(|turns| turns * 360.0)
                })?;
            degrees.is_finite().then_some(GradientDirection::Angle(degrees))
        }
    }
}

struct RadialPrelude {
    shape: RadialShape,
    extent: RadialExtent,
    center: (f32, f32),
}

/// `radial-gradient([circle|ellipse] [<extent>] [at <position>]?, ...)`.
/// The whole part must match, so a part that is really a color stop fails and
/// the caller treats every part as stops.
/// Every prelude token is a keyword and never a color, so a first part made
/// entirely of them is unambiguously a prelude; a real color stop never
/// matches and the caller treats every part as stops.
fn parse_radial_prelude(part: &str) -> Option<RadialPrelude> {
    let mut prelude = RadialPrelude {
        shape: RadialShape::Ellipse,
        extent: RadialExtent::FarthestCorner,
        center: (0.5, 0.5),
    };
    let tokens = part.split_whitespace().collect::<Vec<_>>();
    let mut index = 0;
    while index < tokens.len() {
        match tokens[index] {
            "circle" => prelude.shape = RadialShape::Circle,
            "ellipse" => prelude.shape = RadialShape::Ellipse,
            "closest-side" => prelude.extent = RadialExtent::ClosestSide,
            "closest-corner" => prelude.extent = RadialExtent::ClosestCorner,
            "farthest-side" => prelude.extent = RadialExtent::FarthestSide,
            "farthest-corner" => prelude.extent = RadialExtent::FarthestCorner,
            "at" => {
                let (center, consumed) = parse_radial_position(&tokens[index + 1..])?;
                prelude.center = center;
                index += consumed;
            }
            _ => return None,
        }
        index += 1;
    }
    Some(prelude)
}

/// `<position>` after `at`: one or two of the box keywords or percentages,
/// in either keyword order. Returns the centre as width/height fractions.
fn parse_radial_position(tokens: &[&str]) -> Option<((f32, f32), usize)> {
    let horizontal = |token: &str| match token {
        "left" => Some(0.0),
        "center" => Some(0.5),
        "right" => Some(1.0),
        _ => None,
    };
    let vertical = |token: &str| match token {
        "top" => Some(0.0),
        "center" => Some(0.5),
        "bottom" => Some(1.0),
        _ => None,
    };
    let percent = |token: &str| {
        token
            .strip_suffix('%')
            .and_then(|rest| rest.trim().parse::<f32>().ok())
            .filter(|value| value.is_finite())
            .map(|value| (value / 100.0).clamp(0.0, 1.0))
    };
    match tokens {
        [one] => {
            let center = horizontal(one)
                .map(|x| (x, 0.5))
                .or_else(|| vertical(one).map(|y| (0.5, y)))
                .or_else(|| percent(one).map(|x| (x, 0.5)))?;
            Some((center, 1))
        }
        [first, second, ..] => {
            if let (Some(x), Some(y)) = (horizontal(first), vertical(second)) {
                return Some(((x, y), 2));
            }
            if let (Some(y), Some(x)) = (vertical(first), horizontal(second)) {
                return Some(((x, y), 2));
            }
            if let (Some(x), Some(y)) = (percent(first), percent(second)) {
                return Some(((x, y), 2));
            }
            let (x, y) = if let Some(x) = horizontal(first) {
                let y = vertical(second).or_else(|| percent(second))?;
                (x, y)
            } else if let Some(x) = percent(first) {
                let y = vertical(second)?;
                (x, y)
            } else if let Some(y) = vertical(first) {
                let x = horizontal(second).or_else(|| percent(second))?;
                (x, y)
            } else {
                return None;
            };
            Some(((x, y), 2))
        }
        [] => None,
    }
}

/// Stop colors, authored positions, and the mask of `currentColor` stops
/// (left transparent here).
fn parse_gradient_stops(parts: &[&str]) -> Option<(Vec<Color>, Vec<Option<f32>>, u64)> {
    let mut colors = Vec::with_capacity(parts.len());
    let mut positions = Vec::with_capacity(parts.len());
    let mut current = 0;
    for (index, part) in parts.iter().enumerate() {
        let (color, position) = parse_gradient_stop(part)?;
        colors.push(match color {
            ColorValue::Color(color) => color,
            ColorValue::Current => {
                if index < 64 {
                    current |= 1 << index;
                }
                Color::TRANSPARENT
            }
        });
        positions.push(position);
    }
    Some((colors, positions, current))
}

/// One stop: a color optionally followed by one percentage position. The
/// position is the last whitespace-separated token at paren depth zero, so
/// functional colors with inner spaces or commas never split.
fn parse_gradient_stop(part: &str) -> Option<(ColorValue, Option<f32>)> {
    let part = part.trim();
    if let Some(index) = last_top_level_space(part) {
        if let Some(position) = parse_stop_position(part[index..].trim()) {
            let color = parse_color_value(part[..index].trim())?;
            return Some((color, Some(position)));
        }
    }
    Some((parse_color_value(part)?, None))
}

fn parse_stop_position(token: &str) -> Option<f32> {
    let value = token
        .strip_suffix('%')?
        .trim()
        .parse::<f32>()
        .ok()?;
    value
        .is_finite()
        .then(|| (value / 100.0).clamp(0.0, 1.0))
}

fn last_top_level_space(value: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut last = None;
    for (index, ch) in value.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.checked_sub(1)?,
            ch if ch.is_whitespace() && depth == 0 => last = Some(index),
            _ => {}
        }
    }
    last
}

/// Fill CSS stop-position defaults and clamp ascending: the first unpinned
/// stop takes 0, the last 1, and unpinned middles space evenly between their
/// pinned neighbours. A position at or below its predecessor pins equal to it
/// (the CSS hard-band rule).
fn resolve_gradient_stops(colors: Vec<Color>, authored: Vec<Option<f32>>) -> Vec<GradientStop> {
    let count = colors.len();
    let positions = if authored.iter().all(Option::is_none) {
        (0..count)
            .map(|index| index as f32 / count.saturating_sub(1).max(1) as f32)
            .collect::<Vec<_>>()
    } else {
        let mut positions = authored;
        positions[0] = Some(positions[0].unwrap_or(0.0));
        positions[count - 1] = Some(positions[count - 1].unwrap_or(1.0));
        let mut index = 1;
        while index < count - 1 {
            if positions[index].is_none() {
                let start = index - 1;
                let mut end = index;
                while end + 1 < count - 1 && positions[end + 1].is_none() {
                    end += 1;
                }
                let (from, to) = (
                    positions[start].expect("run starts after a pinned stop"),
                    positions[end + 1].expect("run ends before a pinned stop"),
                );
                let span = (end + 1 - start) as f32;
                for offset in 0..=(end - index) {
                    positions[index + offset] =
                        Some(from + (to - from) * ((offset + 1) as f32 / span));
                }
                index = end + 1;
            } else {
                index += 1;
            }
        }
        let mut previous = 0.0f32;
        for position in positions.iter_mut() {
            let resolved = position
                .expect("every stop position resolves")
                .clamp(0.0, 1.0)
                .max(previous);
            *position = Some(resolved);
            previous = resolved;
        }
        positions
            .into_iter()
            .map(|position| position.expect("every stop position resolves"))
            .collect()
    };
    colors
        .into_iter()
        .zip(positions)
        .map(|(color, position)| GradientStop { color, position })
        .collect()
}

pub fn parse_box_shadows(value: &str) -> Vec<BoxShadow> {
    parse_box_shadows_with_current_color(value).0
}

/// [`parse_box_shadows`], with bit `i` of the mask set when layer `i` is
/// colored `currentColor`; such a layer's color is transparent until
/// [`ComputedStyle::resolve_current_color`] runs.
pub fn parse_box_shadows_with_current_color(value: &str) -> (Vec<BoxShadow>, u64) {
    if value.trim() == "none" {
        return (Vec::new(), 0);
    }
    let Some(layers) = split_paint_list(value)
        .unwrap_or_default()
        .iter()
        .map(|item| parse_single_box_shadow(item))
        .collect::<Option<Vec<_>>>()
    else {
        return (Vec::new(), 0);
    };
    let mut current = 0;
    let shadows = layers
        .into_iter()
        .enumerate()
        .map(|(index, (shadow, follows_color))| {
            if follows_color && index < 64 {
                current |= 1 << index;
            }
            shadow
        })
        .collect();
    (shadows, current)
}

#[cfg(test)]
pub(super) fn parse_box_shadow(value: &str) -> BoxShadow {
    parse_box_shadows(value)
        .first()
        .copied()
        .unwrap_or(BoxShadow::NONE)
}

fn parse_single_box_shadow(value: &str) -> Option<(BoxShadow, bool)> {
    let mut inset = false;
    let mut color = None;
    let mut lengths = Vec::new();
    let normalized = value.replace(['\t', '\n', '\r'], " ");
    for token in split_paren_aware(&normalized, ' ') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        if token == "inset" {
            if inset {
                return None;
            }
            inset = true;
        } else if let Some(parsed) = parse_color_value(token) {
            if color.replace(parsed).is_some() {
                return None;
            }
        } else {
            let length = token
                .strip_suffix("px")
                .unwrap_or(token)
                .parse::<f32>()
                .ok()?;
            if !length.is_finite() {
                return None;
            }
            lengths.push(length);
        }
    }
    if !(2..=4).contains(&lengths.len()) {
        return None;
    }
    // An omitted color is `currentColor`, as in CSS; the stylesheet parser
    // drops an authored `currentColor` because it is the default.
    let (color, follows_color) = match color.unwrap_or(ColorValue::Current) {
        ColorValue::Color(color) => (color, false),
        ColorValue::Current => (Color::TRANSPARENT, true),
    };
    let shadow = BoxShadow {
        offset_x: lengths[0],
        offset_y: lengths[1],
        blur_radius: lengths.get(2).copied().unwrap_or(0.0).max(0.0),
        spread_radius: lengths.get(3).copied().unwrap_or(0.0),
        color,
        inset,
    };
    Some((shadow, follows_color))
}

/// `text-shadow: none | <shadow>#`, each shadow being two offsets, an
/// optional non-negative blur radius (`px` or unitless) and an optional
/// color before or after the lengths. An omitted color is `currentColor`.
/// A malformed list yields no shadows rather than a valid prefix.
pub fn parse_text_shadows(value: &str) -> Vec<TextShadow> {
    if value.trim().eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    split_paint_list(value)
        .unwrap_or_default()
        .iter()
        .map(|item| parse_single_text_shadow(item))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

fn parse_single_text_shadow(value: &str) -> Option<TextShadow> {
    let mut color = None;
    let mut color_trails_lengths = false;
    let mut lengths = Vec::new();
    let normalized = value.replace(['\t', '\n', '\r'], " ");
    for token in split_paren_aware(&normalized, ' ') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        if let Some(parsed) = parse_color_value(token) {
            // Lengths form one run: a color may lead or trail it, not split it.
            if color.replace(parsed).is_some() || lengths.len() == 1 {
                return None;
            }
            color_trails_lengths = !lengths.is_empty();
        } else {
            let length = token
                .strip_suffix("px")
                .unwrap_or(token)
                .parse::<f32>()
                .ok()
                .filter(|length| length.is_finite())?;
            if color_trails_lengths {
                return None;
            }
            lengths.push(length);
        }
    }
    if !(2..=3).contains(&lengths.len()) {
        return None;
    }
    let blur_radius = lengths.get(2).copied().unwrap_or(0.0);
    if blur_radius < 0.0 {
        return None;
    }
    let (color, follows_color) = match color.unwrap_or(ColorValue::Current) {
        ColorValue::Current => (Color::TRANSPARENT, true),
        ColorValue::Color(color) => (color, false),
    };
    Some(TextShadow {
        offset_x: lengths[0],
        offset_y: lengths[1],
        blur_radius,
        color,
        follows_color,
    })
}

/// `aspect-ratio: auto | <number> | <number> / <number>`.
///
/// Returns `None` for `auto` and for any ratio that is not a usable positive
/// finite number, so a malformed value leaves the box sized by its own axes
/// rather than collapsing it.
pub(super) fn parse_aspect_ratio(s: &str) -> Option<f32> {
    let s = s.trim();
    if s.is_empty() || s == "auto" {
        return None;
    }
    let (width, height) = match s.split_once('/') {
        Some((width, height)) => (
            width.trim().parse::<f32>().ok()?,
            height.trim().parse::<f32>().ok()?,
        ),
        None => (s.parse::<f32>().ok()?, 1.0),
    };
    let ratio = width / height;
    (ratio.is_finite() && ratio > 0.0).then_some(ratio)
}

/// `min-*` / `max-*` accept every `width`/`height` value plus the CSS keyword
/// `none`, which — like `auto` — means "no constraint".
pub(super) fn parse_size_constraint(s: &str) -> Dimension {
    match s.trim() {
        "none" => Dimension::Auto,
        other => parse_dimension(other),
    }
}

/// A box size as authored: resolved, or relative to the node's font.
#[derive(Debug, Clone, Copy)]
pub(super) enum BoxSize {
    Dimension(Dimension),
    Font(FontLength),
}

pub(super) fn parse_box_size(value: &str) -> BoxSize {
    match FontLength::parse(value) {
        Some(length) => BoxSize::Font(length),
        None => BoxSize::Dimension(parse_dimension(value)),
    }
}

pub(super) fn parse_box_size_constraint(value: &str) -> BoxSize {
    match FontLength::parse(value) {
        Some(length) => BoxSize::Font(length),
        None => BoxSize::Dimension(parse_size_constraint(value)),
    }
}

/// `letter-spacing`: `normal` and unknown values are zero.
pub(super) fn parse_letter_spacing(value: &str) -> BoxSize {
    match FontLength::parse(value) {
        Some(length) => BoxSize::Font(length),
        None => BoxSize::Dimension(Dimension::Px(parse_px(value))),
    }
}

/// `font-size-adjust`: a positive x-height ratio; anything else is `none`.
pub(super) fn parse_font_size_adjust(value: &str) -> Option<f32> {
    value
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|ratio| ratio.is_finite() && *ratio > 0.0)
}

impl ComputedStyle {
    pub(super) fn set_box_size(&mut self, slot: FontLengthSlot, size: BoxSize) {
        match size {
            BoxSize::Dimension(value) => {
                self.set_font_length(slot, None);
                match slot {
                    FontLengthSlot::Width => self.width = value,
                    FontLengthSlot::Height => self.height = value,
                    FontLengthSlot::MinWidth => self.min_width = value,
                    FontLengthSlot::MaxWidth => self.max_width = value,
                    FontLengthSlot::MinHeight => self.min_height = value,
                    FontLengthSlot::MaxHeight => self.max_height = value,
                    FontLengthSlot::LetterSpacing => {}
                }
            }
            BoxSize::Font(length) => self.set_font_length(slot, Some(length)),
        }
    }

    pub(super) fn set_letter_spacing(&mut self, value: BoxSize) {
        match value {
            BoxSize::Font(length) => {
                self.set_font_length(FontLengthSlot::LetterSpacing, Some(length));
            }
            BoxSize::Dimension(value) => {
                self.set_font_length(FontLengthSlot::LetterSpacing, None);
                self.letter_spacing = match value {
                    Dimension::Px(px) => px,
                    _ => 0.0,
                };
            }
        }
    }
}

pub(super) fn parse_dimension(s: &str) -> Dimension {
    let s = s.trim();
    match s {
        "auto" => Dimension::Auto,
        "content" | "max-content" | "min-content" => Dimension::Content,
        "fit" | "fit-content" => Dimension::Fit,
        _ if s.ends_with('%') => Dimension::Percent(s.trim_end_matches('%').parse().unwrap_or(0.0)),
        _ => Dimension::Px(parse_px(s)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flex_shorthand_parses_three_fields_without_extra_tokens() {
        let mut style = ComputedStyle::default();

        apply_flex_shorthand(&mut style, "2 3 240px ignored");

        assert_eq!(style.flex_grow, 2.0);
        assert_eq!(style.flex_shrink, 3.0);
        assert_eq!(style.flex_basis, Dimension::Px(240.0));
    }

    #[test]
    fn flex_shorthand_ignores_incomplete_values() {
        let mut style = ComputedStyle::default();
        style.flex_grow = 9.0;
        style.flex_shrink = 8.0;
        style.flex_basis = Dimension::Px(7.0);

        apply_flex_shorthand(&mut style, "1 2");

        assert_eq!(style.flex_grow, 9.0);
        assert_eq!(style.flex_shrink, 8.0);
        assert_eq!(style.flex_basis, Dimension::Px(7.0));
    }

    #[test]
    fn overflow_shorthand_parses_without_collecting_extra_tokens() {
        assert_eq!(
            parse_overflow_shorthand("hidden auto ignored"),
            (Overflow::Hidden, Overflow::Auto)
        );
        assert_eq!(
            parse_overflow_shorthand("scroll"),
            (Overflow::Scroll, Overflow::Scroll)
        );
        assert_eq!(
            parse_overflow_shorthand(""),
            (Overflow::Visible, Overflow::Visible)
        );
    }

    #[test]
    fn transform_origin_parses_without_collecting_extra_tokens() {
        assert_eq!(
            parse_transform_origin("25% bottom ignored"),
            TransformOrigin {
                x: TransformOriginValue::Percent(25.0),
                y: TransformOriginValue::Percent(100.0),
            }
        );
        assert_eq!(
            parse_transform_origin("left"),
            TransformOrigin {
                x: TransformOriginValue::Percent(0.0),
                y: TransformOriginValue::Percent(50.0),
            }
        );
        assert_eq!(parse_transform_origin(""), TransformOrigin::default());
    }

    #[test]
    fn border_and_outline_shorthands_parse_functional_colours() {
        let mut style = ComputedStyle::default();
        apply_outline_shorthand(
            &mut style,
            "4000px solid color-mix(in srgb, #000000 30%, transparent)",
        );
        assert_eq!(style.outline.width, 4000.0);
        assert_eq!(style.outline.color.a, 77, "{:?}", style.outline.color);

        apply_border_shorthand(&mut style, "2px solid rgba(255, 0, 0, 0.5)");
        assert_eq!(style.border_width, Edges::all(2.0));
        assert_eq!((style.border_color.top.r, style.border_color.top.a), (255, 128));

        assert_eq!(
            parse_border_color_shorthand("color-mix(in srgb, #ffffff 50%, transparent)").a,
            128
        );
    }
}
