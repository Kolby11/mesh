//! Style AST — CSS-like styling with theme token references.

/// The style block containing all rules for a component.
#[derive(Debug, Clone)]
pub struct StyleBlock {
    pub rules: Vec<StyleRule>,
    pub keyframes: Vec<KeyframeRule>,
    /// The style body in the owning `.mesh` source.
    pub span: crate::SourceSpan,
}

/// A single style rule: selector + declarations.
#[derive(Debug, Clone, PartialEq)]
pub struct StyleRule {
    pub selector: Selector,
    pub declarations: Vec<Declaration>,
    pub container_query: Option<ContainerQuery>,
    /// The `@context` condition the rule sits in, if any.
    pub context: Option<mesh_core_theme::ContextCondition>,
}

/// A simplified CSS container query evaluated against the current container size.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ContainerQuery {
    pub min_width: Option<f32>,
    pub max_width: Option<f32>,
    pub min_height: Option<f32>,
    pub max_height: Option<f32>,
}

impl ContainerQuery {
    pub fn matches(&self, width: f32, height: f32) -> bool {
        if let Some(min_width) = self.min_width
            && width < min_width
        {
            return false;
        }
        if let Some(max_width) = self.max_width
            && width > max_width
        {
            return false;
        }
        if let Some(min_height) = self.min_height
            && height < min_height
        {
            return false;
        }
        if let Some(max_height) = self.max_height
            && height > max_height
        {
            return false;
        }

        true
    }

    pub fn intersect(self, other: Self) -> Self {
        Self {
            min_width: match (self.min_width, other.min_width) {
                (Some(left), Some(right)) => Some(left.max(right)),
                (Some(value), None) | (None, Some(value)) => Some(value),
                (None, None) => None,
            },
            max_width: match (self.max_width, other.max_width) {
                (Some(left), Some(right)) => Some(left.min(right)),
                (Some(value), None) | (None, Some(value)) => Some(value),
                (None, None) => None,
            },
            min_height: match (self.min_height, other.min_height) {
                (Some(left), Some(right)) => Some(left.max(right)),
                (Some(value), None) | (None, Some(value)) => Some(value),
                (None, None) => None,
            },
            max_height: match (self.max_height, other.max_height) {
                (Some(left), Some(right)) => Some(left.min(right)),
                (Some(value), None) | (None, Some(value)) => Some(value),
                (None, None) => None,
            },
        }
    }
}

pub use mesh_core_theme::css::{Combinator, ModuleScope, Selector};

/// A pre-compiled selector shape used at runtime by `StyleResolver`.
///
/// Lowered from `Selector` during the compile/lower stage. Only selectors that
/// MESH can afford to match at runtime are representable here; unsupported
/// selectors (complex selectors, `:has()`, etc.) are rejected with a
/// diagnostic before reaching this type.
#[derive(Debug, Clone)]
pub enum LoweredSelector {
    Simple(SimpleSelector),
    State(SimpleSelector, StateSelector),
}

/// The structural part of a lowered selector: optional tag, optional id, class set.
#[derive(Debug, Clone, Default)]
pub struct SimpleSelector {
    pub tag: Option<String>,
    pub id: Option<String>,
    pub classes: Vec<String>,
}

/// Runtime state that a selector can match against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateSelector {
    Hover,
    Focus,
    Active,
    Disabled,
    Checked,
}

/// A single CSS-like property declaration.
#[derive(Debug, Clone, PartialEq)]
pub struct Declaration {
    pub property: String,
    pub value: StyleValue,
}

/// Where the jumps land in a CSS `steps()` timing function. The legacy `start`
/// / `end` keywords map onto `JumpStart` / `JumpEnd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StepPosition {
    /// Jump at the start of each interval (`jump-start` / `start`).
    JumpStart,
    /// Jump at the end of each interval (`jump-end` / `end`). CSS default.
    #[default]
    JumpEnd,
    /// No jump at either end — `n` stops including both 0 and 1 (`jump-none`).
    JumpNone,
    /// Jump at both ends — neither 0 nor 1 is held (`jump-both`).
    JumpBoth,
}

/// A validated CSS timing function shared by component parsing and computed
/// element animation styles.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum TransitionEasing {
    Linear,
    Ease,
    EaseIn,
    #[default]
    EaseOut,
    EaseInOut,
    CubicBezier(f32, f32, f32, f32),
    Steps(u32, StepPosition),
    /// `spring(<stiffness>, <damping> [, <mass>])`: a damped spring released
    /// from 0 toward 1 at rest, its motion until it settles stretched over the
    /// transition's duration. An underdamped spring overshoots.
    Spring(f32, f32, f32),
}

impl std::hash::Hash for TransitionEasing {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Self::CubicBezier(a, b, c, d) => {
                a.to_bits().hash(state);
                b.to_bits().hash(state);
                c.to_bits().hash(state);
                d.to_bits().hash(state);
            }
            Self::Steps(count, position) => {
                count.hash(state);
                position.hash(state);
            }
            Self::Spring(stiffness, damping, mass) => {
                stiffness.to_bits().hash(state);
                damping.to_bits().hash(state);
                mass.to_bits().hash(state);
            }
            _ => {}
        }
    }
}

/// Parse one of the timing functions supported by MESH's animation sampler.
///
/// Component parsing uses this strict form so a keyframe-local timing
/// function can never enter the runtime as an unvalidated string. The element
/// style resolver may still choose its historical defaulting behavior for
/// unsupported authored declarations.
pub fn parse_easing(value: &str) -> Option<TransitionEasing> {
    let trimmed = value.trim();
    match trimmed {
        "linear" => Some(TransitionEasing::Linear),
        "ease" => Some(TransitionEasing::Ease),
        "ease-in" => Some(TransitionEasing::EaseIn),
        "ease-out" => Some(TransitionEasing::EaseOut),
        "ease-in-out" => Some(TransitionEasing::EaseInOut),
        "step-start" => Some(TransitionEasing::Steps(1, StepPosition::JumpStart)),
        "step-end" => Some(TransitionEasing::Steps(1, StepPosition::JumpEnd)),
        _ if trimmed.starts_with("steps(") => parse_steps(trimmed),
        _ if trimmed.starts_with("spring(") => parse_spring(trimmed),
        _ => parse_cubic_bezier(trimmed),
    }
}

fn parse_steps(value: &str) -> Option<TransitionEasing> {
    let inner = value
        .strip_prefix("steps(")
        .and_then(|rest| rest.strip_suffix(')'))?;
    let mut parts = inner.split(',');
    let count = parts.next()?.trim().parse::<u32>().ok()?;
    if count == 0 {
        return None;
    }
    let position = match parts.next().map(str::trim) {
        None => StepPosition::JumpEnd,
        Some("jump-start") | Some("start") => StepPosition::JumpStart,
        Some("jump-end") | Some("end") => StepPosition::JumpEnd,
        Some("jump-none") => StepPosition::JumpNone,
        Some("jump-both") => StepPosition::JumpBoth,
        Some(_) => return None,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(TransitionEasing::Steps(count, position))
}

fn parse_spring(value: &str) -> Option<TransitionEasing> {
    let inner = value
        .strip_prefix("spring(")
        .and_then(|rest| rest.strip_suffix(')'))?;
    let parts: Vec<f32> = inner
        .split(',')
        .map(|part| part.trim().parse::<f32>())
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let (stiffness, damping, mass) = match parts.as_slice() {
        [stiffness, damping] => (*stiffness, *damping, 1.0),
        [stiffness, damping, mass] => (*stiffness, *damping, *mass),
        _ => return None,
    };
    (stiffness.is_finite()
        && damping.is_finite()
        && mass.is_finite()
        && stiffness > 0.0
        && damping > 0.0
        && mass > 0.0)
        .then_some(TransitionEasing::Spring(stiffness, damping, mass))
}

fn parse_cubic_bezier(value: &str) -> Option<TransitionEasing> {
    let inner = value
        .strip_prefix("cubic-bezier(")
        .and_then(|rest| rest.strip_suffix(')'))?;
    let parts: Vec<f32> = inner
        .split(',')
        .map(|part| part.trim().parse::<f32>())
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    if parts.len() != 4 || parts.iter().any(|part| !part.is_finite()) {
        return None;
    }
    Some(TransitionEasing::CubicBezier(
        parts[0].clamp(0.0, 1.0),
        parts[1],
        parts[2].clamp(0.0, 1.0),
        parts[3],
    ))
}

/// A named `@keyframes` rule parsed from a style block.
#[derive(Debug, Clone)]
pub struct KeyframeRule {
    pub name: String,
    pub stops: Vec<KeyframeStop>,
}

/// A keyframe stop with component declarations and validated easing.
pub type KeyframeStop = mesh_core_theme::css::KeyframeStop<Vec<Declaration>, TransitionEasing>;

/// Reserved variable-store key prefix under which resolved component-prop values
/// are published, so `StyleValue::Prop(name)` resolves through the same variable
/// map as `var(--…)`. See `docs/spec/03-components.md`.
pub const PROP_VAR_PREFIX: &str = "--mesh-prop-";

/// The variable-store key that holds the resolved value of prop `name`.
pub fn prop_variable_key(name: &str) -> String {
    format!("{PROP_VAR_PREFIX}{name}")
}

pub use mesh_core_theme::css::{StyleValue, classify_style_value};

impl StyleBlock {
    /// Rewrite relative `url(...)` asset paths in this block's declarations
    /// (rules and keyframe stops) so they resolve against `asset_base`, the
    /// declaring component file's directory. Unresolvable forms — absolute
    /// paths, URL schemes, `data:` URIs, `..` escapes — pass through
    /// unchanged, and `var(--token)` / `prop(...)` values keep their runtime
    /// resolution order.
    /// Whether any literal declaration names a `url(...)`, the only values
    /// [`Self::absolutize_urls`] can rewrite.
    pub fn mentions_url(&self) -> bool {
        let literal_url = |declaration: &Declaration| matches!(&declaration.value, StyleValue::Literal(value) if value.contains("url("));
        self.rules
            .iter()
            .flat_map(|rule| &rule.declarations)
            .chain(
                self.keyframes
                    .iter()
                    .flat_map(|keyframes| &keyframes.stops)
                    .flat_map(|stop| &stop.declarations),
            )
            .any(literal_url)
    }

    pub fn absolutize_urls(&mut self, asset_base: &std::path::Path) {
        for rule in &mut self.rules {
            for declaration in &mut rule.declarations {
                match &declaration.value {
                    StyleValue::Var(_) | StyleValue::Prop(_) => continue,
                    StyleValue::Literal(value) => {
                        declaration.value =
                            StyleValue::Literal(absolutize_declaration_urls(value, asset_base));
                    }
                }
            }
        }
        for keyframes in &mut self.keyframes {
            for stop in &mut keyframes.stops {
                for declaration in &mut stop.declarations {
                    match &declaration.value {
                        StyleValue::Var(_) | StyleValue::Prop(_) => continue,
                        StyleValue::Literal(value) => {
                            declaration.value =
                                StyleValue::Literal(absolutize_declaration_urls(value, asset_base));
                        }
                    }
                }
            }
        }
    }
}

fn absolutize_declaration_urls(value: &str, asset_base: &std::path::Path) -> String {
    let mut rewritten = value.to_string();
    let mut search = 0;
    while let Some(open) = rewritten[search..].find("url(") {
        let open = open + search;
        let content_start = open + "url(".len();
        let Some(close_rel) = rewritten[content_start..].find(')') else {
            break;
        };
        let close = content_start + close_rel;
        let Some(resolved) =
            mesh_core_files::resolve_asset_url(asset_base, &rewritten[content_start..close])
        else {
            search = close;
            continue;
        };
        let resolved = resolved.to_string_lossy().into_owned();
        rewritten.replace_range(content_start..close, &resolved);
        search = content_start + resolved.len();
    }
    rewritten
}

pub fn is_transition_safe_keyframe_property(property: &str) -> bool {
    mesh_core_theme::css::is_transition_safe_keyframe_property(property)
}

#[cfg(test)]
mod easing_tests {
    use super::*;

    #[test]
    fn cubic_bezier_rejects_nonfinite_coordinates_and_allows_overshoot() {
        for invalid in [
            "cubic-bezier(NaN, 0, 1, 1)",
            "cubic-bezier(0, 1e99, 1, 1)",
            "cubic-bezier(0, 0, -inf, 1)",
            "cubic-bezier(0, 0, 1, NaN)",
        ] {
            assert_eq!(parse_easing(invalid), None, "{invalid}");
        }
        assert_eq!(
            parse_easing("cubic-bezier(0, -1, 1, 2)"),
            Some(TransitionEasing::CubicBezier(0.0, -1.0, 1.0, 2.0))
        );
    }

    #[test]
    fn spring_parses_with_an_optional_mass_and_rejects_non_positive_terms() {
        assert_eq!(
            parse_easing("spring(120, 22)"),
            Some(TransitionEasing::Spring(120.0, 22.0, 1.0))
        );
        assert_eq!(
            parse_easing("spring(300, 18, 2)"),
            Some(TransitionEasing::Spring(300.0, 18.0, 2.0))
        );
        for invalid in ["spring(0, 10)", "spring(100, -1)", "spring(100)", "spring(1, 2, 3, 4)"] {
            assert_eq!(parse_easing(invalid), None, "{invalid}");
        }
    }
}
