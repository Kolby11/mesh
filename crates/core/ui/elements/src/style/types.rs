use std::collections::HashMap;
use std::sync::Arc;

use mesh_core_component::style::StyleValue;
use mesh_core_theme::TokenValue;

use super::{ColorInterpolation, FontLengths, TransitionEasing};

/// Author-facing style diagnostic emitted while resolving supported shell CSS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleDiagnostic {
    pub property: String,
    pub selector: Option<String>,
    pub message: String,
}

/// The inherited text properties whose authored state must survive a style
/// resolution and any later targeted restyle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StylePropertyMask {
    pub color: bool,
    pub font_family: bool,
    pub font_size: bool,
    pub font_weight: bool,
    pub line_height: bool,
    pub font_style: bool,
    pub letter_spacing: bool,
    pub text_align: bool,
    pub text_direction: bool,
    pub text_shadow: bool,
    pub text_transform: bool,
    pub font_feature_settings: bool,
    pub font_size_adjust: bool,
}

impl StylePropertyMask {
    /// Mark every inherited field affected by a supported CSS declaration.
    pub fn mark_property(&mut self, property: &str) {
        match property {
            "color" => self.color = true,
            "font" => {
                self.font_family = true;
                self.font_size = true;
                self.font_weight = true;
                self.line_height = true;
                self.font_style = true;
            }
            "font-family" => self.font_family = true,
            "font-size" => self.font_size = true,
            "font-weight" => self.font_weight = true,
            "line-height" => self.line_height = true,
            "font-style" => self.font_style = true,
            "letter-spacing" => self.letter_spacing = true,
            "text-align" => self.text_align = true,
            "direction" => self.text_direction = true,
            "text-shadow" => self.text_shadow = true,
            "text-transform" => self.text_transform = true,
            "font-feature-settings" => self.font_feature_settings = true,
            "font-size-adjust" => self.font_size_adjust = true,
            _ => {}
        }
    }

    /// True when every field set by this mask is already set by `accumulated`.
    pub fn adds_nothing_to(self, accumulated: Self) -> bool {
        (!self.color || accumulated.color)
            && (!self.font_family || accumulated.font_family)
            && (!self.font_size || accumulated.font_size)
            && (!self.font_weight || accumulated.font_weight)
            && (!self.line_height || accumulated.line_height)
            && (!self.font_style || accumulated.font_style)
            && (!self.letter_spacing || accumulated.letter_spacing)
            && (!self.text_align || accumulated.text_align)
            && (!self.text_direction || accumulated.text_direction)
            && (!self.text_shadow || accumulated.text_shadow)
            && (!self.text_transform || accumulated.text_transform)
            && (!self.font_feature_settings || accumulated.font_feature_settings)
            && (!self.font_size_adjust || accumulated.font_size_adjust)
    }
}

impl std::ops::BitOrAssign for StylePropertyMask {
    fn bitor_assign(&mut self, rhs: Self) {
        self.color |= rhs.color;
        self.font_family |= rhs.font_family;
        self.font_size |= rhs.font_size;
        self.font_weight |= rhs.font_weight;
        self.line_height |= rhs.line_height;
        self.font_style |= rhs.font_style;
        self.letter_spacing |= rhs.letter_spacing;
        self.text_align |= rhs.text_align;
        self.text_direction |= rhs.text_direction;
        self.text_shadow |= rhs.text_shadow;
        self.text_transform |= rhs.text_transform;
        self.font_feature_settings |= rhs.font_feature_settings;
        self.font_size_adjust |= rhs.font_size_adjust;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleProfileStatus {
    Implemented,
    DiagnosticOnly,
    Deferred,
    OutOfScope,
}

impl StyleProfileStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Implemented => "implemented",
            Self::DiagnosticOnly => "diagnostic-only",
            Self::Deferred => "deferred",
            Self::OutOfScope => "out-of-scope",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StyleProfileProperty {
    pub property: &'static str,
    pub category: &'static str,
    pub status: StyleProfileStatus,
}

const STYLE_PROFILE_PROPERTIES: &[StyleProfileProperty] = &[
    StyleProfileProperty {
        property: "background",
        category: "color",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "background-color",
        category: "color",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "color",
        category: "color",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border",
        category: "border",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-color",
        category: "border",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-top-color",
        category: "border",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-right-color",
        category: "border",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-bottom-color",
        category: "border",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-left-color",
        category: "border",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-width",
        category: "border",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-top",
        category: "border",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-right",
        category: "border",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-bottom",
        category: "border",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-left",
        category: "border",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-top-width",
        category: "border",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-right-width",
        category: "border",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-bottom-width",
        category: "border",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-left-width",
        category: "border",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-radius",
        category: "radius",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "corner-shape",
        category: "radius",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "corner-top-left-shape",
        category: "radius",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "corner-top-right-shape",
        category: "radius",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "corner-bottom-right-shape",
        category: "radius",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "corner-bottom-left-shape",
        category: "radius",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-top-left-radius",
        category: "radius",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-top-right-radius",
        category: "radius",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-bottom-right-radius",
        category: "radius",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-bottom-left-radius",
        category: "radius",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "aspect-ratio",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "display",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "visibility",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "opacity",
        category: "opacity",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "pointer-events",
        category: "interaction",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "cursor",
        category: "interaction",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "overflow",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "overflow-x",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "overflow-y",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "width",
        category: "size",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "height",
        category: "size",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "min-width",
        category: "size",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "max-width",
        category: "size",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "min-height",
        category: "size",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "max-height",
        category: "size",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "padding",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "padding-top",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "padding-right",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "padding-bottom",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "padding-left",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "padding-x",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "padding-y",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "padding-inline",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "padding-block",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "margin",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "margin-top",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "margin-right",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "margin-bottom",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "margin-left",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "margin-x",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "margin-y",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "margin-inline",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "margin-block",
        category: "spacing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "open-origin",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "exclusive-zone",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "font",
        category: "font",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "font-family",
        category: "font",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "font-size",
        category: "font",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "font-weight",
        category: "font",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "font-style",
        category: "font",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "line-height",
        category: "font",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "letter-spacing",
        category: "font",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "text-transform",
        category: "font",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "font-feature-settings",
        category: "font",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "font-size-adjust",
        category: "font",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "text-align",
        category: "font",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "text-overflow",
        category: "font",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "line-clamp",
        category: "font",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "-webkit-line-clamp",
        category: "font",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "direction",
        category: "font",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "flex",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "flex-direction",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "flex-wrap",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "flex-grow",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "flex-shrink",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "flex-basis",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "justify-content",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "align-items",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "align-self",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "align-content",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "gap",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "row-gap",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "column-gap",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "gap-x",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "position",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "z-index",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "inset",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "top",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "right",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "bottom",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "left",
        category: "layout",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "transition",
        category: "transition",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "transition-property",
        category: "transition",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "transition-duration",
        category: "transition",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "transition-delay",
        category: "transition",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "transition-timing-function",
        category: "transition",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "animation",
        category: "animation",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "animation-name",
        category: "animation",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "animation-duration",
        category: "animation",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "animation-delay",
        category: "animation",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "animation-timing-function",
        category: "animation",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "animation-iteration-count",
        category: "animation",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "animation-direction",
        category: "animation",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "animation-fill-mode",
        category: "animation",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "animation-play-state",
        category: "animation",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "transform",
        category: "transform",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "transform-origin",
        category: "transform",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "box-shadow",
        category: "shadow",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "text-shadow",
        category: "shadow",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "outline",
        category: "outline",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "outline-width",
        category: "outline",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "outline-color",
        category: "outline",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "outline-offset",
        category: "outline",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "outline-style",
        category: "outline",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "scroll-margin",
        category: "scroll",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "scroll-margin-top",
        category: "scroll",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "scroll-margin-right",
        category: "scroll",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "scroll-margin-bottom",
        category: "scroll",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "scroll-margin-left",
        category: "scroll",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "scrollbar-gutter",
        category: "scroll",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "filter",
        category: "filter",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "backdrop-filter",
        category: "filter",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "mix-blend-mode",
        category: "compositing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "mask-image",
        category: "compositing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "scroll-fade",
        category: "compositing",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "border-style",
        category: "border",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "object-fit",
        category: "image",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "background-image",
        category: "image",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "background-size",
        category: "image",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "background-repeat",
        category: "image",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "color-interpolation-method",
        category: "transition",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "linear-gradient",
        category: "gradient",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "radial-gradient",
        category: "gradient",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "grid-template-columns",
        category: "layout",
        status: StyleProfileStatus::OutOfScope,
    },
    StyleProfileProperty {
        property: "float",
        category: "layout",
        status: StyleProfileStatus::OutOfScope,
    },
    StyleProfileProperty {
        property: "white-space",
        category: "font",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "container-type",
        category: "layout",
        status: StyleProfileStatus::OutOfScope,
    },
    StyleProfileProperty {
        property: "text-wrap",
        category: "font",
        status: StyleProfileStatus::OutOfScope,
    },
    StyleProfileProperty {
        property: "tooltip-anchor",
        category: "tooltip",
        status: StyleProfileStatus::Implemented,
    },
    StyleProfileProperty {
        property: "tooltip-offset",
        category: "tooltip",
        status: StyleProfileStatus::Implemented,
    },
];

pub fn supported_css_properties() -> &'static [&'static str] {
    super::resolve::lowered_css_properties()
}

pub fn is_supported_css_property(property: &str) -> bool {
    property.starts_with("--") || supported_css_properties().contains(&property)
}

pub fn style_profile_properties() -> &'static [StyleProfileProperty] {
    STYLE_PROFILE_PROPERTIES
}

pub fn style_profile_status(property: &str) -> Option<StyleProfileStatus> {
    if property.starts_with("--") {
        return Some(StyleProfileStatus::Implemented);
    }

    STYLE_PROFILE_PROPERTIES
        .iter()
        .find(|entry| entry.property == property)
        .map(|entry| entry.status)
}

pub fn is_transition_safe_keyframe_property(property: &str) -> bool {
    mesh_core_component::style::is_transition_safe_keyframe_property(property)
}

/// Where a tooltip should appear relative to the hovered element.
///
/// Set via the `tooltip-anchor` CSS property. Elements use this to declare
/// their preferred tooltip placement. The shell applies screen-edge avoidance
/// automatically — if the preferred placement would overflow, it flips to the
/// opposite side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TooltipAnchor {
    /// Use the shell's global default positioning strategy.
    #[default]
    Auto,
    /// Centered below the element (preferred), flipping above on overflow.
    Bottom,
    /// Centered above the element (preferred), flipping below on overflow.
    Top,
    /// Left of the element (preferred), flipping right on overflow.
    Left,
    /// Right of the element (preferred), flipping left on overflow.
    Right,
    /// Place the tooltip near the cursor.
    Cursor,
}

/// Whether a layer surface reserves the measured root box at its anchored
/// edge. This is intentionally a CSS property on the component root rather
/// than a manifest number: the reservation follows the box as CSS changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SurfaceExclusiveZone {
    /// Reserve the root's border box plus its margin on the anchored edge.
    #[default]
    Auto,
    /// Do not reserve compositor space; the surface is an overlay/HUD.
    None,
    /// Ignore every other surface's exclusive zone and extend to the anchored
    /// edge (layer-shell `-1`): wallpapers and full-output backdrops.
    Ignore,
}

/// Where a surface or popover opens from and closes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OpenOrigin {
    /// The element that opened it.
    #[default]
    Trigger,
    /// Nowhere: only the authored entering and exiting styles play.
    None,
}

impl OpenOrigin {
    pub fn from_css(value: &str) -> Option<Self> {
        match value.trim() {
            "trigger" => Some(Self::Trigger),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

impl SurfaceExclusiveZone {
    pub fn from_css(value: &str) -> Option<Self> {
        match value.trim() {
            "auto" => Some(Self::Auto),
            "none" => Some(Self::None),
            "ignore" => Some(Self::Ignore),
            _ => None,
        }
    }
}

impl TooltipAnchor {
    pub fn from_css(value: &str) -> Option<Self> {
        match value.trim() {
            "auto" => Some(Self::Auto),
            "bottom" => Some(Self::Bottom),
            "top" => Some(Self::Top),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "cursor" => Some(Self::Cursor),
            _ => None,
        }
    }
}

/// Custom properties and prop values by name. A cascade looks these up for
/// every `var()` and copies them for every node that declares one, so the map
/// uses a hasher that is fast on short names.
pub type StyleVariables = HashMap<String, StyleValue, ahash::RandomState>;

/// A node's CSS custom properties: immutable, shared between a parent and
/// every descendant that declares none of its own, and fingerprinted once.
///
/// Cloning is a reference-count increment. Values with the same entries built
/// on one thread share storage while any of them is alive, so comparing them
/// is a pointer check. Two values are equal when they
/// hold the same entries; [`fingerprint`](Self::fingerprint) is independent of
/// map iteration order.
#[derive(Clone)]
pub struct CustomProperties(Arc<CustomPropertiesInner>);

struct CustomPropertiesInner {
    map: StyleVariables,
    fingerprint: u64,
}

impl CustomProperties {
    pub fn new(map: StyleVariables) -> Self {
        let fingerprint = custom_properties_fingerprint(&map);
        // A node that declares variables rebuilds the same map on every
        // restyle; sharing it spares each descendant a comparison by entry.
        INTERNED_PROPERTIES.with_borrow_mut(|interned| interned.share(map, fingerprint))
    }

    /// A stable hash of the entries, computed when the value was built.
    pub fn fingerprint(&self) -> u64 {
        self.0.fingerprint
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

thread_local! {
    static INTERNED_PROPERTIES: std::cell::RefCell<InternedProperties> =
        std::cell::RefCell::default();
}

/// The live maps built on this thread, by fingerprint.
#[derive(Default)]
struct InternedProperties {
    by_fingerprint: HashMap<u64, std::sync::Weak<CustomPropertiesInner>>,
    /// Table size at which dead entries are next dropped.
    sweep_at: usize,
}

impl InternedProperties {
    fn share(&mut self, map: StyleVariables, fingerprint: u64) -> CustomProperties {
        if let Some(known) = self
            .by_fingerprint
            .get(&fingerprint)
            .and_then(std::sync::Weak::upgrade)
            && known.map == map
        {
            return CustomProperties(known);
        }
        if self.by_fingerprint.len() >= self.sweep_at {
            self.by_fingerprint
                .retain(|_, properties| properties.strong_count() > 0);
            self.sweep_at = (self.by_fingerprint.len() * 2).max(64);
        }
        let properties = Arc::new(CustomPropertiesInner { map, fingerprint });
        self.by_fingerprint
            .insert(fingerprint, Arc::downgrade(&properties));
        CustomProperties(properties)
    }
}

fn custom_properties_fingerprint(map: &StyleVariables) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut entries: Vec<_> = map.iter().collect();
    entries.sort_unstable_by(|left, right| left.0.cmp(right.0));
    let mut hasher = std::hash::DefaultHasher::new();
    entries.len().hash(&mut hasher);
    for (key, value) in entries {
        key.hash(&mut hasher);
        value.hash(&mut hasher);
    }
    hasher.finish()
}

impl Default for CustomProperties {
    fn default() -> Self {
        static EMPTY: std::sync::LazyLock<CustomProperties> =
            std::sync::LazyLock::new(|| CustomProperties::new(HashMap::default()));
        EMPTY.clone()
    }
}

impl std::ops::Deref for CustomProperties {
    type Target = StyleVariables;

    fn deref(&self) -> &Self::Target {
        &self.0.map
    }
}

impl From<StyleVariables> for CustomProperties {
    fn from(map: StyleVariables) -> Self {
        Self::new(map)
    }
}

impl PartialEq for CustomProperties {
    fn eq(&self, other: &Self) -> bool {
        self.ptr_eq(other)
            || (self.0.fingerprint == other.0.fingerprint && self.0.map == other.0.map)
    }
}

impl std::fmt::Debug for CustomProperties {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.map.fmt(formatter)
    }
}

/// Which combinator left-hand sides (prefixes) a node's ancestors match,
/// numbered by one style rule index. Descendant and child combinators match
/// through these bits instead of walking ancestors, so they propagate like
/// any other inherited value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct SelectorAncestry {
    /// Revision of the rule index whose prefix table numbers the bits; zero
    /// when no rule set with combinators produced them.
    pub revision: u64,
    /// Prefixes the parent matches, for `>`.
    pub parent: u128,
    /// Prefixes any ancestor matches, for descendant combinators.
    pub ancestors: u128,
}

/// Fully resolved style for a widget node.
#[derive(Debug, Clone, PartialEq)]
pub struct ComputedStyle {
    /// Scale already applied to absolute computed lengths.
    pub ui_scale: f32,
    pub text_scale: f32,
    /// Styles for paint-time parts whose geometry belongs to scrolling or text.
    pub paint_parts: Arc<std::collections::BTreeMap<String, ComputedStyle>>,
    /// CSS custom properties after this node's cascade. Keeping them on the
    /// immutable style snapshot lets both initial tree construction and
    /// targeted restyles pass inherited variables without a separate side
    /// channel.
    pub custom_properties: CustomProperties,
    /// The node's inherited context set (`orientation`, `edge`, `form`, …).
    /// `@context` rules match against it and descendants inherit it.
    pub context: mesh_core_theme::ContextSetId,
    /// Combinator ancestry this node resolved with, and the ancestry it
    /// passes to its children. Both stay default under rule sets without
    /// combinators.
    pub ancestry: SelectorAncestry,
    pub child_ancestry: SelectorAncestry,
    /// Authored inherited properties that won the node's cascade.
    pub explicit_properties: StylePropertyMask,
    /// Inherited properties copied from the parent during this resolution.
    pub inherited_properties: StylePropertyMask,
    pub width: Dimension,
    pub height: Dimension,
    pub min_width: Dimension,
    pub max_width: Dimension,
    pub min_height: Dimension,
    pub max_height: Dimension,
    pub padding: Edges,
    pub margin: Edges,
    /// Layer-surface reservation policy for the component root.
    pub surface_exclusive_zone: SurfaceExclusiveZone,
    pub open_origin: OpenOrigin,
    pub border_width: Edges,
    pub border_style: BorderStyle,
    pub background_color: Color,
    pub background_paint: BackgroundPaint,
    /// `background-size` of `background_paint`.
    pub background_size: BackgroundSize,
    /// `background-repeat` of `background_paint`.
    pub background_repeat: BackgroundRepeat,
    pub object_fit: ObjectFit,
    pub border_color: BorderColors,
    pub border_radius: Corners,
    pub corner_shape: CornerShapes,
    pub opacity: f32,
    pub transform: Transform2D,
    pub transform_origin: TransformOrigin,
    pub box_shadow: BoxShadow,
    /// Shadows after the first, in CSS front-to-back order.
    pub additional_box_shadows: Vec<BoxShadow>,
    pub outline: Outline,
    /// `scroll-margin`: how far beyond the border box scrolling an element
    /// into view keeps clear of the viewport edge.
    pub scroll_margin: Edges,
    pub filter: VisualFilter,
    pub backdrop_filter: VisualFilter,
    pub mix_blend_mode: BlendMode,
    /// `mask-image`: an alpha mask over the element's border box, applied to
    /// the element and its descendants as one group (04 §12.4).
    pub mask_image: Option<Arc<MaskImage>>,
    /// `scroll-fade`: the length over which a scroll container fades its
    /// edges, applied only at edges with content scrolled out of view.
    pub scroll_fade: f32,
    /// How transitions and keyframes on this element mix colors.
    pub color_interpolation: ColorInterpolation,
    pub transitions: Arc<[TransitionStyle]>,
    /// The independently authored transition longhand lists used to rebuild
    /// `transitions` while declarations are being applied. Keeping the source
    /// lists preserves their values when a later property list changes length.
    pub transition_longhands: Option<Arc<TransitionLonghands>>,
    /// Resolved keyframe list. Use `Arc::make_mut` before editing a shared style.
    pub animations: Arc<[AnimationStyle]>,
    pub overflow_x: Overflow,
    pub overflow_y: Overflow,
    pub scrollbar_gutter: ScrollbarGutter,
    pub scrollbar_gutter_explicit: bool,
    pub fallback_scrollbar_thickness: Option<f32>,
    pub font_family: Arc<str>,
    pub font_size: f32,
    pub font_weight: u16,
    pub color: Color,
    pub text_align: TextAlign,
    pub line_height: f32,
    pub font_style: FontStyle,
    pub letter_spacing: f32,
    /// Case mapping applied to text before it is shaped and measured.
    pub text_transform: TextTransform,
    /// OpenType features as `tag` or `tag=value` entries separated by commas,
    /// the form the `font-features` attribute takes. Empty for none.
    pub font_feature_settings: Arc<str>,
    /// `font-size-adjust`: the x-height, as a share of `font_size`, that text
    /// is drawn at whatever its font. `None` is `none`.
    pub font_size_adjust: Option<f32>,
    /// What `font_size_adjust` multiplies `font_size` by for the current font.
    pub font_size_ratio: f32,
    pub text_overflow: TextOverflow,
    /// `line-clamp` / `-webkit-line-clamp`: wrapped text shows at most this
    /// many lines and ends the last one in an ellipsis. `None` is `none`.
    pub line_clamp: Option<u32>,
    pub white_space: WhiteSpace,
    pub text_direction: TextDirection,
    /// `text-shadow` layers in CSS front-to-back order; inherited.
    pub text_shadows: Arc<[TextShadow]>,
    pub display: Display,
    pub visibility: Visibility,
    /// `pointer-events`; `None` inherits the parent's value, as in CSS.
    pub pointer_events: Option<PointerEvents>,
    /// `cursor`; `None` inherits the parent's value, as in CSS.
    pub cursor: Option<Cursor>,
    pub direction: FlexDirection,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    pub align_content: AlignContent,
    pub gap: f32,
    pub row_gap: Option<f32>,
    pub column_gap: Option<f32>,
    /// Gaps authored in `em`. `row_gap`/`column_gap` hold their pixel values
    /// for the node's current `font_size`.
    pub gap_em: GapEm,
    /// Lengths authored in `em`, `ch` or `ex`; the fields they belong to hold
    /// the pixel values for the current font. `None` when there are none.
    pub font_lengths: Option<Arc<FontLengths>>,
    /// Color properties authored as `currentColor`. Their fields hold `color`
    /// as of the last [`ComputedStyle::resolve_current_color`].
    pub current_color: CurrentColorUses,
    /// `width / height` the box keeps when only one axis is determined, so a
    /// square control can take its size from the container instead of pinning
    /// both axes. `None` is CSS `aspect-ratio: auto`.
    pub aspect_ratio: Option<f32>,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: Dimension,
    pub flex_wrap: FlexWrap,
    pub align_self: AlignSelf,
    pub position: Position,
    pub z_index: i32,
    pub inset_top: Option<f32>,
    pub inset_right: Option<f32>,
    pub inset_bottom: Option<f32>,
    pub inset_left: Option<f32>,
    /// Percentage insets (`left: 50%`). A side set here takes precedence over
    /// its `inset_*` length and resolves against the containing block.
    pub inset_percent: InsetPercentages,
    /// Variable-font axis values for icon font packs (Material Symbols et
    /// al.). Sourced from CSS custom properties `--icon-fill`,
    /// `--icon-weight`, `--icon-grade`, `--icon-optical-size`. `None`
    /// means "use the font's default for this axis"; `Some` overrides it.
    /// Silently ignored when the resolved icon is a file (SVG/PNG) or
    /// when the font pack doesn't expose the axis.
    pub icon_fill: Option<f32>,
    pub icon_weight: Option<f32>,
    pub icon_grade: Option<f32>,
    pub icon_optical_size: Option<f32>,
    /// Per-element tooltip placement override. Set via the `tooltip-anchor`
    /// CSS property. `Auto` defers to the shell's global default.
    pub tooltip_anchor: TooltipAnchor,
    /// Per-element tooltip offset override in CSS pixels (horizontal, vertical).
    /// Set via the `tooltip-offset` CSS property. `None` uses the shell default.
    pub tooltip_offset: Option<(f32, f32)>,
    /// Set when a transition wrote an interpolated sample over this style's
    /// animatable values. Resolution builds a fresh style with it cleared, so
    /// while it is set nothing has restyled the node since that sample and its
    /// animatable values are not the authored ones — a frame that reuses the
    /// retained style must not read them as a new transition target.
    pub animated_sample: bool,
}

impl ComputedStyle {
    /// Scrollbar bar thickness in logical pixels, `ui_scale` included (part
    /// styles resolve with their host): the `width` of the host's `::track`
    /// part, else the resolved `--scrollbar-thickness`, or `None` for the
    /// built-in 6px.
    pub fn scrollbar_thickness(&self) -> Option<f32> {
        match self.paint_parts.get("track").map(|part| part.width) {
            Some(Dimension::Px(width)) if width >= 1.0 => Some(width),
            _ => self.fallback_scrollbar_thickness.filter(|&width| width >= 1.0),
        }
    }

    /// Logical distance from the host's border-box edge to the inner side of
    /// its scrollbar track: the 4px inset plus the bar thickness.
    pub fn scrollbar_gutter_extent(&self) -> f32 {
        4.0 * self.ui_scale + self.scrollbar_thickness().unwrap_or(6.0 * self.ui_scale)
    }

    /// Extra space between the inner border edge and the padding edge reserved
    /// by `scrollbar-gutter` on scrollable axes.
    pub fn scrollbar_gutter_insets(&self) -> Edges {
        if self.scrollbar_gutter == ScrollbarGutter::Auto {
            return Edges::zero();
        }
        let extent = self.scrollbar_gutter_extent();
        let both = self.scrollbar_gutter == ScrollbarGutter::StableBothEdges;
        let vertical = self.overflow_y.is_scrollable();
        let horizontal = self.overflow_x.is_scrollable();
        Edges {
            top: if horizontal && both {
                (extent - self.border_width.top).max(0.0)
            } else {
                0.0
            },
            right: if vertical {
                (extent - self.border_width.right).max(0.0)
            } else {
                0.0
            },
            bottom: if horizontal {
                (extent - self.border_width.bottom).max(0.0)
            } else {
                0.0
            },
            left: if vertical && both {
                (extent - self.border_width.left).max(0.0)
            } else {
                0.0
            },
        }
    }

    /// The most lines a text node lays out: its `line-clamp`, or one line
    /// for `text-overflow: ellipsis` without a clamp.
    pub fn text_line_limit(&self) -> Option<u32> {
        self.line_clamp
            .or((self.text_overflow == TextOverflow::Ellipsis).then_some(1))
    }

    /// Space this container's layout puts between consecutive children along
    /// its flex direction.
    pub fn main_axis_gap(&self) -> f32 {
        match self.direction {
            FlexDirection::Column | FlexDirection::ColumnReverse => self.row_gap.unwrap_or(self.gap),
            FlexDirection::Row | FlexDirection::RowReverse => self.column_gap.unwrap_or(self.gap),
        }
    }

    /// The size text is shaped and drawn at, after `font-size-adjust`.
    pub fn used_font_size(&self) -> f32 {
        self.font_size * self.font_size_ratio
    }

    /// `line_height` relative to [`Self::used_font_size`], so an adjusted
    /// font keeps the line spacing of its authored size.
    pub fn used_line_height(&self) -> f32 {
        self.line_height / self.font_size_ratio
    }

    /// Recompute every font-relative value. Anything that replaces the font
    /// or its size after the cascade (inheritance, text scaling) calls this.
    pub fn resolve_font_lengths(&mut self) {
        self.font_size_ratio = 1.0;
        if self.font_size_adjust.is_some() || self.font_lengths.is_some() {
            self.resolve_font_metric_lengths();
        }
        if let Some(em) = self.gap_em.row {
            self.row_gap = Some(em * self.font_size);
        }
        if let Some(em) = self.gap_em.column {
            self.column_gap = Some(em * self.font_size);
        }
    }

    /// Copy `color` into every property authored as `currentColor`. Anything
    /// that replaces `color` after the cascade (inheritance, a transition
    /// sample) calls this.
    pub fn resolve_current_color(&mut self) {
        let color = self.color;
        if self
            .text_shadows
            .iter()
            .any(|shadow| shadow.follows_color && shadow.color != color)
        {
            self.text_shadows = self
                .text_shadows
                .iter()
                .map(|&shadow| {
                    if shadow.follows_color {
                        TextShadow { color, ..shadow }
                    } else {
                        shadow
                    }
                })
                .collect();
        }
        let uses = self.current_color;
        if uses == CurrentColorUses::default() {
            return;
        }
        if uses.background {
            self.background_color = self.color;
        }
        if uses.border_top {
            self.border_color.top = self.color;
        }
        if uses.border_right {
            self.border_color.right = self.color;
        }
        if uses.border_bottom {
            self.border_color.bottom = self.color;
        }
        if uses.border_left {
            self.border_color.left = self.color;
        }
        if uses.outline {
            self.outline.color = self.color;
        }
        for_each_bit(uses.box_shadows, |layer| {
            let shadow = if layer == 0 {
                Some(&mut self.box_shadow)
            } else {
                self.additional_box_shadows.get_mut(layer - 1)
            };
            if let Some(shadow) = shadow {
                shadow.color = color;
            }
        });
        if uses.gradient_stops != 0 {
            self.background_paint.set_stop_colors(uses.gradient_stops, color);
        }
    }

    /// Whether `other` feeds layout the same inputs as `self`. Fields that
    /// only change painting, animation setup or inheritance bookkeeping are
    /// ignored; any other field counts, so a newly added field is layout
    /// relevant until listed here.
    pub fn same_layout_inputs(&self, other: &Self) -> bool {
        let mut probe = other.clone();
        probe.custom_properties = self.custom_properties.clone();
        probe.context = self.context;
        probe.ancestry = self.ancestry;
        probe.child_ancestry = self.child_ancestry;
        probe.explicit_properties = self.explicit_properties;
        probe.inherited_properties = self.inherited_properties;
        probe.scrollbar_gutter_explicit = self.scrollbar_gutter_explicit;
        probe.background_color = self.background_color;
        probe.background_paint = self.background_paint.clone();
        probe.background_size = self.background_size;
        probe.background_repeat = self.background_repeat;
        probe.border_color = self.border_color;
        probe.border_radius = self.border_radius;
        probe.corner_shape = self.corner_shape;
        probe.opacity = self.opacity;
        probe.transform = self.transform;
        probe.transform_origin = self.transform_origin;
        probe.box_shadow = self.box_shadow;
        probe.additional_box_shadows = self.additional_box_shadows.clone();
        probe.text_shadows = self.text_shadows.clone();
        probe.outline = self.outline;
        probe.scroll_margin = self.scroll_margin;
        probe.filter = self.filter.clone();
        probe.backdrop_filter = self.backdrop_filter.clone();
        probe.mix_blend_mode = self.mix_blend_mode;
        probe.mask_image = self.mask_image.clone();
        probe.scroll_fade = self.scroll_fade;
        probe.color_interpolation = self.color_interpolation;
        probe.transitions = self.transitions.clone();
        probe.transition_longhands = self.transition_longhands.clone();
        probe.animations = self.animations.clone();
        probe.color = self.color;
        probe.current_color = self.current_color;
        probe.z_index = self.z_index;
        probe.visibility = self.visibility;
        probe.tooltip_anchor = self.tooltip_anchor;
        probe.tooltip_offset = self.tooltip_offset;
        probe.animated_sample = self.animated_sample;
        self == &probe
    }
}

impl Default for ComputedStyle {
    fn default() -> Self {
        static DEFAULT_ANIMATIONS: std::sync::LazyLock<Arc<[AnimationStyle]>> =
            std::sync::LazyLock::new(|| Arc::from([AnimationStyle::default()]));
        static EMPTY_PARTS: std::sync::LazyLock<Arc<std::collections::BTreeMap<String, ComputedStyle>>> =
            std::sync::LazyLock::new(Arc::default);
        static DEFAULT_FONT_FAMILY: std::sync::LazyLock<Arc<str>> =
            std::sync::LazyLock::new(|| Arc::from("Inter"));
        static DEFAULT_TRANSITIONS: std::sync::LazyLock<Arc<[TransitionStyle]>> =
            std::sync::LazyLock::new(|| Arc::from([TransitionStyle::default()]));
        Self {
            paint_parts: Arc::clone(&EMPTY_PARTS),
            ui_scale: 1.0,
            text_scale: 1.0,
            custom_properties: CustomProperties::default(),
            context: mesh_core_theme::ContextSetId::DEFAULT,
            ancestry: SelectorAncestry::default(),
            child_ancestry: SelectorAncestry::default(),
            explicit_properties: StylePropertyMask::default(),
            inherited_properties: StylePropertyMask::default(),
            width: Dimension::Auto,
            height: Dimension::Auto,
            min_width: Dimension::Auto,
            max_width: Dimension::Auto,
            min_height: Dimension::Auto,
            max_height: Dimension::Auto,
            padding: Edges::zero(),
            margin: Edges::zero(),
            surface_exclusive_zone: SurfaceExclusiveZone::Auto,
            open_origin: OpenOrigin::Trigger,
            border_width: Edges::zero(),
            border_style: BorderStyle::Solid,
            background_color: Color::TRANSPARENT,
            background_paint: BackgroundPaint::None,
            background_size: BackgroundSize::default(),
            background_repeat: BackgroundRepeat::default(),
            object_fit: ObjectFit::Fill,
            border_color: BorderColors::all(Color::TRANSPARENT),
            border_radius: Corners::zero(),
            corner_shape: CornerShapes::default(),
            opacity: 1.0,
            transform: Transform2D::IDENTITY,
            transform_origin: TransformOrigin::default(),
            box_shadow: BoxShadow::NONE,
            additional_box_shadows: Vec::new(),
            outline: Outline::NONE,
            scroll_margin: Edges::zero(),
            filter: VisualFilter::NONE,
            backdrop_filter: VisualFilter::NONE,
            mix_blend_mode: BlendMode::Normal,
            mask_image: None,
            scroll_fade: 0.0,
            color_interpolation: ColorInterpolation::Auto,
            transitions: Arc::clone(&DEFAULT_TRANSITIONS),
            transition_longhands: None,
            animations: Arc::clone(&DEFAULT_ANIMATIONS),
            overflow_x: Overflow::Visible,
            overflow_y: Overflow::Visible,
            scrollbar_gutter: ScrollbarGutter::Auto,
            scrollbar_gutter_explicit: false,
            fallback_scrollbar_thickness: None,
            font_family: Arc::clone(&DEFAULT_FONT_FAMILY),
            font_size: 14.0,
            font_weight: 400,
            color: Color::WHITE,
            text_align: TextAlign::Left,
            line_height: 1.4,
            font_style: FontStyle::Normal,
            letter_spacing: 0.0,
            text_transform: TextTransform::None,
            font_feature_settings: Arc::from(""),
            font_size_adjust: None,
            font_size_ratio: 1.0,
            text_overflow: TextOverflow::Clip,
            line_clamp: None,
            white_space: WhiteSpace::Normal,
            text_direction: TextDirection::Ltr,
            text_shadows: TextShadow::empty_list(),
            display: Display::Flex,
            visibility: Visibility::Visible,
            pointer_events: None,
            cursor: None,
            direction: FlexDirection::Row,
            justify_content: JustifyContent::Start,
            align_items: AlignItems::Stretch,
            align_content: AlignContent::Stretch,
            gap: 0.0,
            row_gap: None,
            column_gap: None,
            gap_em: GapEm::default(),
            font_lengths: None,
            current_color: CurrentColorUses::default(),
            aspect_ratio: None,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: Dimension::Auto,
            flex_wrap: FlexWrap::NoWrap,
            align_self: AlignSelf::Auto,
            position: Position::Static,
            z_index: 0,
            inset_top: None,
            inset_right: None,
            inset_bottom: None,
            inset_left: None,
            inset_percent: InsetPercentages::default(),
            icon_fill: None,
            icon_weight: None,
            icon_grade: None,
            icon_optical_size: None,
            tooltip_anchor: TooltipAnchor::Auto,
            tooltip_offset: None,
            animated_sample: false,
        }
    }
}

/// Which color properties follow the node's `color` (`currentColor`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CurrentColorUses {
    /// `color` itself is `currentColor` or `inherit`: it takes the parent's
    /// color even when an earlier rule set one.
    pub color: bool,
    pub background: bool,
    pub border_top: bool,
    pub border_right: bool,
    pub border_bottom: bool,
    pub border_left: bool,
    pub outline: bool,
    /// Bit `i` set: `box-shadow` layer `i` (0 is `box_shadow`, later layers
    /// index `additional_box_shadows`). Layers past 64 never follow.
    pub box_shadows: u64,
    /// Bit `i` set: gradient stop `i` of `background_paint`. Stops past 64
    /// never follow.
    pub gradient_stops: u64,
}

fn for_each_bit(mask: u64, mut visit: impl FnMut(usize)) {
    let mut rest = mask;
    while rest != 0 {
        visit(rest.trailing_zeros() as usize);
        rest &= rest - 1;
    }
}

/// Gap tracks authored as multiples of the font size (`gap: 0.5em`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GapEm {
    pub row: Option<f32>,
    pub column: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Dimension {
    Auto,
    Px(f32),
    Percent(f32),
    Content,
    Fit,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edges {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl Edges {
    pub fn zero() -> Self {
        Self {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }
    }

    pub fn all(value: f32) -> Self {
        Self {
            top: value,
            right: value,
            bottom: value,
            left: value,
        }
    }

    pub fn horizontal(&self) -> f32 {
        self.left + self.right
    }

    pub fn vertical(&self) -> f32 {
        self.top + self.bottom
    }

    pub fn plus(&self, other: Edges) -> Edges {
        Edges {
            top: self.top + other.top,
            right: self.right + other.right,
            bottom: self.bottom + other.bottom,
            left: self.left + other.left,
        }
    }
}

/// The color of each border side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BorderColors {
    pub top: Color,
    pub right: Color,
    pub bottom: Color,
    pub left: Color,
}

impl BorderColors {
    pub const fn all(color: Color) -> Self {
        Self {
            top: color,
            right: color,
            bottom: color,
            left: color,
        }
    }

    /// Sides in `top`, `right`, `bottom`, `left` order.
    pub fn sides(self) -> [Color; 4] {
        [self.top, self.right, self.bottom, self.left]
    }

    /// Whether any side with a positive width in `widths` has a visible
    /// color.
    pub fn paints(self, widths: &Edges) -> bool {
        self.sized_sides(widths).any(|color| color.a > 0)
    }

    /// Whether every side that paints is fully opaque.
    pub fn is_opaque(self, widths: &Edges) -> bool {
        self.sized_sides(widths)
            .all(|color| color.a == 0 || color.a == 255)
    }

    /// The one visible color shared by every side with a positive width, or
    /// `None` when those sides differ or nothing paints.
    pub fn uniform(self, widths: &Edges) -> Option<Color> {
        let mut sized = self.sized_sides(widths);
        let first = sized.next().filter(|color| color.a > 0)?;
        sized.all(|color| color == first).then_some(first)
    }

    fn sized_sides(self, widths: &Edges) -> impl Iterator<Item = Color> {
        self.sides()
            .into_iter()
            .zip([widths.top, widths.right, widths.bottom, widths.left])
            .filter(|(_, width)| *width > 0.0)
            .map(|(color, _)| color)
    }
}

impl From<Color> for BorderColors {
    fn from(color: Color) -> Self {
        Self::all(color)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Corners {
    pub top_left: f32,
    pub top_right: f32,
    pub bottom_right: f32,
    pub bottom_left: f32,
}

impl Corners {
    pub fn zero() -> Self {
        Self {
            top_left: 0.0,
            top_right: 0.0,
            bottom_right: 0.0,
            bottom_left: 0.0,
        }
    }

    pub fn all(value: f32) -> Self {
        Self {
            top_left: value,
            top_right: value,
            bottom_right: value,
            bottom_left: value,
        }
    }
}

/// Fit nonnegative radii to the box, preserving their proportions when any
/// pair would overlap along a side.
pub fn normalize_corners(width: f32, height: f32, corners: Corners) -> Corners {
    let corners = Corners {
        top_left: corners.top_left.max(0.0),
        top_right: corners.top_right.max(0.0),
        bottom_left: corners.bottom_left.max(0.0),
        bottom_right: corners.bottom_right.max(0.0),
    };
    // Two finite authored radii can exceed f32::MAX before they are fitted.
    let tl = f64::from(corners.top_left);
    let tr = f64::from(corners.top_right);
    let bl = f64::from(corners.bottom_left);
    let br = f64::from(corners.bottom_right);
    let horizontal = (tl + tr).max(bl + br);
    let vertical = (tl + bl).max(tr + br);
    let width = f64::from(width.max(0.0));
    let height = f64::from(height.max(0.0));
    if horizontal <= width && vertical <= height {
        return corners;
    }
    let factor = (width / horizontal).min(height / vertical).min(1.0);
    Corners {
        top_left: (tl * factor) as f32,
        top_right: (tr * factor) as f32,
        bottom_left: (bl * factor) as f32,
        bottom_right: (br * factor) as f32,
    }
}

/// CSS `corner-shape` keyword for one corner. `Scoop` curves the corner
/// inward: its arc is centred on the box's corner point, so the quarter disc
/// of the `border-radius` there is removed from the box rather than added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum CornerShape {
    #[default]
    Round,
    Scoop,
}

impl CornerShape {
    /// Unsupported keywords (`bevel`, `notch`, `squircle`, `superellipse()`)
    /// resolve to `round`.
    pub fn from_css(value: &str) -> Self {
        match value.trim() {
            "scoop" => Self::Scoop,
            _ => Self::Round,
        }
    }
}

/// Per-corner [`CornerShape`], in the same order as [`Corners`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct CornerShapes {
    pub top_left: CornerShape,
    pub top_right: CornerShape,
    pub bottom_right: CornerShape,
    pub bottom_left: CornerShape,
}

impl CornerShapes {
    /// The `corner-shape` shorthand: one to four keywords expanding like
    /// `border-radius`.
    pub fn from_css(value: &str) -> Self {
        let shapes: Vec<_> = value
            .split_whitespace()
            .map(CornerShape::from_css)
            .collect();
        let [top_left, top_right, bottom_right, bottom_left] = match shapes.as_slice() {
            [all] => [*all; 4],
            [a, b] => [*a, *b, *a, *b],
            [a, b, c] => [*a, *b, *c, *b],
            [a, b, c, d, ..] => [*a, *b, *c, *d],
            [] => [CornerShape::Round; 4],
        };
        Self {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        }
    }

    /// Whether any corner with a radius in `radii` is scooped.
    pub fn scoops(self, radii: Corners) -> bool {
        (self.top_left == CornerShape::Scoop && radii.top_left > 0.0)
            || (self.top_right == CornerShape::Scoop && radii.top_right > 0.0)
            || (self.bottom_right == CornerShape::Scoop && radii.bottom_right > 0.0)
            || (self.bottom_left == CornerShape::Scoop && radii.bottom_left > 0.0)
    }

    /// `radii` with every scooped corner squared off: a scooped box paints as
    /// this shape under a clip that removes the scoops.
    pub fn round_radii(self, radii: Corners) -> Corners {
        let keep = |shape: CornerShape, radius: f32| {
            if shape == CornerShape::Scoop {
                0.0
            } else {
                radius
            }
        };
        Corners {
            top_left: keep(self.top_left, radii.top_left),
            top_right: keep(self.top_right, radii.top_right),
            bottom_right: keep(self.bottom_right, radii.bottom_right),
            bottom_left: keep(self.bottom_left, radii.bottom_left),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Overflow {
    Visible,
    Hidden,
    Auto,
    Scroll,
}

impl Overflow {
    pub fn clips_contents(self) -> bool {
        !matches!(self, Self::Visible)
    }

    /// Whether this axis lets the user scroll to reveal clipped content.
    /// `Hidden` clips like `Auto`/`Scroll` but never scrolls.
    pub fn is_scrollable(self) -> bool {
        matches!(self, Self::Auto | Self::Scroll)
    }

    pub fn shows_scrollbar_when_overflowing(self) -> bool {
        self.is_scrollable()
    }

    pub fn always_shows_scrollbar(self) -> bool {
        matches!(self, Self::Scroll)
    }
}

/// Space reserved between the border edge and the padding edge for a scroll
/// container's bars (`scrollbar-gutter` / `--scrollbar-gutter`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ScrollbarGutter {
    /// Overlay scrollbars: bars paint over the padding box and take no layout space.
    #[default]
    Auto,
    /// Reserve the scrollbar extent (`4px` inset + bar thickness) on the
    /// scrollable axis's bar edge (right for vertical, bottom for horizontal).
    Stable,
    /// Reserve the scrollbar extent on both edges of the scrollable axis so
    /// centred and multi-column content stays symmetric.
    StableBothEdges,
}

impl ScrollbarGutter {
    pub fn from_css(raw: &str) -> Option<Self> {
        let mut tokens = raw.split_whitespace();
        match (tokens.next(), tokens.next(), tokens.next()) {
            (Some(first), None, None) => {
                if first.eq_ignore_ascii_case("auto") || first.eq_ignore_ascii_case("overlay") {
                    Some(Self::Auto)
                } else if first.eq_ignore_ascii_case("stable") {
                    Some(Self::Stable)
                } else {
                    None
                }
            }
            (Some(first), Some(second), None)
                if (first.eq_ignore_ascii_case("stable")
                    && second.eq_ignore_ascii_case("both-edges"))
                    || (first.eq_ignore_ascii_case("both-edges")
                        && second.eq_ignore_ascii_case("stable")) =>
            {
                Some(Self::StableBothEdges)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct StyleContext {
    pub container_width: f32,
    pub container_height: f32,
}

/// Names every non-`all` field of [`TransitionProperties`] exactly once, so the
/// set operations below cannot drift from the struct when a property is added.
macro_rules! for_each_transition_property {
    ($callback:ident) => {
        $callback!(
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
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct TransitionProperties {
    pub all: bool,
    pub border_radius: bool,
    pub border_width: bool,
    pub opacity: bool,
    pub background_color: bool,
    pub border_color: bool,
    pub color: bool,
    pub icon_fill: bool,
    pub icon_weight: bool,
    pub icon_grade: bool,
    pub icon_optical_size: bool,
    pub width: bool,
    pub height: bool,
    pub min_width: bool,
    pub max_width: bool,
    pub min_height: bool,
    pub max_height: bool,
    pub padding: bool,
    pub margin: bool,
    pub transform: bool,
    pub box_shadow: bool,
    pub text_shadow: bool,
    pub filter: bool,
    pub backdrop_filter: bool,
    pub font_size: bool,
    pub letter_spacing: bool,
    pub line_height: bool,
    pub gap: bool,
    pub inset_top: bool,
    pub inset_right: bool,
    pub inset_bottom: bool,
    pub inset_left: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimationPropertyBucket {
    None,
    PaintOnly,
    LayerEffect,
    LayoutAffecting,
}

impl TransitionProperties {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn all() -> Self {
        Self {
            all: true,
            border_radius: true,
            border_width: true,
            opacity: true,
            background_color: true,
            border_color: true,
            color: true,
            icon_fill: true,
            icon_weight: true,
            icon_grade: true,
            icon_optical_size: true,
            width: true,
            height: true,
            min_width: true,
            max_width: true,
            min_height: true,
            max_height: true,
            padding: true,
            margin: true,
            transform: true,
            box_shadow: true,
            text_shadow: true,
            filter: true,
            backdrop_filter: true,
            font_size: true,
            letter_spacing: true,
            line_height: true,
            gap: true,
            inset_top: true,
            inset_right: true,
            inset_bottom: true,
            inset_left: true,
        }
    }

    /// The box-geometry properties. A change to any of them moves layout,
    /// which the layout animation interpolates instead of a style transition;
    /// their `transition` entries supply its timing.
    pub fn box_geometry() -> Self {
        Self {
            width: true,
            height: true,
            min_width: true,
            max_width: true,
            min_height: true,
            max_height: true,
            padding: true,
            margin: true,
            gap: true,
            inset_top: true,
            inset_right: true,
            inset_bottom: true,
            inset_left: true,
            ..Self::none()
        }
    }

    /// No property animates under this mask.
    pub fn is_empty(self) -> bool {
        macro_rules! none_set {
            ($($field:ident),*) => { !(self.all $(|| self.$field)*) };
        }
        for_each_transition_property!(none_set)
    }

    /// Replace the `all` shorthand with the individual flags it stands for, so
    /// the mask can take part in set operations without `all` re-enabling a
    /// property that was just removed.
    fn expanded(self) -> Self {
        if self.all {
            Self {
                all: false,
                ..Self::all()
            }
        } else {
            self
        }
    }

    /// Every property named by either mask.
    pub fn union(self, other: Self) -> Self {
        if self.all || other.all {
            return Self::all();
        }
        let other = other.expanded();
        let mut merged = self.expanded();
        macro_rules! merge {
            ($($field:ident),*) => { $(merged.$field |= other.$field;)* };
        }
        for_each_transition_property!(merge);
        merged
    }

    /// The properties both masks name.
    pub fn intersection(self, other: Self) -> Self {
        self.difference(self.difference(other))
    }

    /// The animatable properties a declaration of `property` writes. A
    /// longhand such as `padding-left` names the property it is part of; a
    /// shorthand such as `border` names every property it sets. `all` names
    /// everything, and a property that is not animatable names nothing.
    pub fn of_property(property: &str) -> Self {
        let mut properties = Self::none();
        match property {
            "all" => return Self::all(),
            "opacity" => properties.opacity = true,
            "background" | "background-color" => properties.background_color = true,
            "color" => properties.color = true,
            "--icon-fill" => properties.icon_fill = true,
            "--icon-weight" => properties.icon_weight = true,
            "--icon-grade" => properties.icon_grade = true,
            "--icon-optical-size" => properties.icon_optical_size = true,
            "width" => properties.width = true,
            "height" => properties.height = true,
            "min-width" => properties.min_width = true,
            "max-width" => properties.max_width = true,
            "min-height" => properties.min_height = true,
            "max-height" => properties.max_height = true,
            "transform" => properties.transform = true,
            "box-shadow" => properties.box_shadow = true,
            "text-shadow" => properties.text_shadow = true,
            "filter" => properties.filter = true,
            "backdrop-filter" => properties.backdrop_filter = true,
            "font" => {
                properties.font_size = true;
                properties.line_height = true;
            }
            "font-size" => properties.font_size = true,
            "letter-spacing" => properties.letter_spacing = true,
            "line-height" => properties.line_height = true,
            "gap" | "column-gap" | "row-gap" | "gap-x" => properties.gap = true,
            "top" => properties.inset_top = true,
            "right" => properties.inset_right = true,
            "bottom" => properties.inset_bottom = true,
            "left" => properties.inset_left = true,
            "inset" => {
                properties.inset_top = true;
                properties.inset_right = true;
                properties.inset_bottom = true;
                properties.inset_left = true;
            }
            _ if property.starts_with("padding") => properties.padding = true,
            _ if property.starts_with("margin") => properties.margin = true,
            _ if property.starts_with("border") => {
                if property.ends_with("radius") {
                    properties.border_radius = true;
                } else if property.ends_with("width") {
                    properties.border_width = true;
                } else if property.ends_with("color") {
                    properties.border_color = true;
                } else if matches!(
                    property,
                    "border" | "border-top" | "border-right" | "border-bottom" | "border-left"
                ) {
                    properties.border_width = true;
                    properties.border_color = true;
                }
            }
            _ => {}
        }
        properties
    }

    /// The properties this mask names that `other` does not.
    pub fn difference(self, other: Self) -> Self {
        if other.all {
            return Self::none();
        }
        let mut remaining = self.expanded();
        macro_rules! subtract {
            ($($field:ident),*) => { $(remaining.$field &= !other.$field;)* };
        }
        for_each_transition_property!(subtract);
        remaining
    }

    pub fn animates_border_radius(self) -> bool {
        self.all || self.border_radius
    }

    pub fn animates_border_width(self) -> bool {
        self.all || self.border_width
    }

    pub fn animates_opacity(self) -> bool {
        self.all || self.opacity
    }

    pub fn animates_background_color(self) -> bool {
        self.all || self.background_color
    }

    pub fn animates_border_color(self) -> bool {
        self.all || self.border_color
    }

    pub fn animates_color(self) -> bool {
        self.all || self.color
    }

    pub fn animates_icon_fill(self) -> bool {
        self.all || self.icon_fill
    }

    pub fn animates_icon_weight(self) -> bool {
        self.all || self.icon_weight
    }

    pub fn animates_icon_grade(self) -> bool {
        self.all || self.icon_grade
    }

    pub fn animates_icon_optical_size(self) -> bool {
        self.all || self.icon_optical_size
    }

    pub fn animates_width(self) -> bool {
        self.all || self.width
    }

    pub fn animates_height(self) -> bool {
        self.all || self.height
    }

    pub fn animates_padding(self) -> bool {
        self.all || self.padding
    }

    pub fn animates_margin(self) -> bool {
        self.all || self.margin
    }

    pub fn animates_transform(self) -> bool {
        self.all || self.transform
    }

    pub fn animates_box_shadow(self) -> bool {
        self.all || self.box_shadow
    }

    pub fn animates_text_shadow(self) -> bool {
        self.all || self.text_shadow
    }

    pub fn animates_filter(self) -> bool {
        self.all || self.filter
    }

    pub fn animates_backdrop_filter(self) -> bool {
        self.all || self.backdrop_filter
    }

    pub fn animates_min_width(self) -> bool {
        self.all || self.min_width
    }

    pub fn animates_max_width(self) -> bool {
        self.all || self.max_width
    }

    pub fn animates_min_height(self) -> bool {
        self.all || self.min_height
    }

    pub fn animates_max_height(self) -> bool {
        self.all || self.max_height
    }

    pub fn animates_font_size(self) -> bool {
        self.all || self.font_size
    }

    pub fn animates_letter_spacing(self) -> bool {
        self.all || self.letter_spacing
    }

    pub fn animates_line_height(self) -> bool {
        self.all || self.line_height
    }

    pub fn animates_gap(self) -> bool {
        self.all || self.gap
    }

    pub fn animates_inset_top(self) -> bool {
        self.all || self.inset_top
    }

    pub fn animates_inset_right(self) -> bool {
        self.all || self.inset_right
    }

    pub fn animates_inset_bottom(self) -> bool {
        self.all || self.inset_bottom
    }

    pub fn animates_inset_left(self) -> bool {
        self.all || self.inset_left
    }

    pub fn affects_layout(self) -> bool {
        self.all
            || self.border_width
            || self.width
            || self.height
            || self.min_width
            || self.max_width
            || self.min_height
            || self.max_height
            || self.padding
            || self.margin
            || self.font_size
            || self.letter_spacing
            || self.line_height
            || self.gap
            || self.inset_top
            || self.inset_right
            || self.inset_bottom
            || self.inset_left
    }

    pub fn animation_bucket(self) -> AnimationPropertyBucket {
        if self.affects_layout() {
            return AnimationPropertyBucket::LayoutAffecting;
        }

        if self.box_shadow || self.filter || self.backdrop_filter {
            return AnimationPropertyBucket::LayerEffect;
        }

        if self.border_radius
            || self.opacity
            || self.background_color
            || self.border_color
            || self.color
            || self.text_shadow
            || self.icon_fill
            || self.icon_weight
            || self.icon_grade
            || self.icon_optical_size
            || self.transform
        {
            return AnimationPropertyBucket::PaintOnly;
        }

        AnimationPropertyBucket::None
    }

    pub fn has_paint_only_animation(self) -> bool {
        self.animation_bucket() == AnimationPropertyBucket::PaintOnly
    }

    pub fn has_layer_effect_animation(self) -> bool {
        self.animation_bucket() == AnimationPropertyBucket::LayerEffect
    }

    pub fn has_layout_affecting_animation(self) -> bool {
        self.animation_bucket() == AnimationPropertyBucket::LayoutAffecting
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform2D {
    pub translate_x: f32,
    pub translate_y: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub rotation: f32,
    /// `skewX`/`skewY` angles in radians.
    pub skew_x: f32,
    pub skew_y: f32,
}

/// Inset percentages per side, as authored (`50` for `50%`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct InsetPercentages {
    pub top: Option<f32>,
    pub right: Option<f32>,
    pub bottom: Option<f32>,
    pub left: Option<f32>,
}

impl InsetPercentages {
    /// The length of one side's inset against `basis`, the containing
    /// block's extent on that axis: its percentage when it has one, else
    /// `length`.
    pub fn resolve(percent: Option<f32>, length: Option<f32>, basis: f32) -> Option<f32> {
        percent.map(|percent| basis * percent / 100.0).or(length)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxShadow {
    pub offset_x: f32,
    pub offset_y: f32,
    pub blur_radius: f32,
    pub spread_radius: f32,
    pub color: Color,
    pub inset: bool,
}

impl BoxShadow {
    pub const NONE: Self = Self {
        offset_x: 0.0,
        offset_y: 0.0,
        blur_radius: 0.0,
        spread_radius: 0.0,
        color: Color::TRANSPARENT,
        inset: false,
    };

    pub fn is_none(self) -> bool {
        self.color.a == 0
            || (self.offset_x == 0.0
                && self.offset_y == 0.0
                && self.blur_radius == 0.0
                && self.spread_radius == 0.0)
    }
}

impl Default for BoxShadow {
    fn default() -> Self {
        Self::NONE
    }
}

/// One `text-shadow` layer: a blurred copy of the glyphs drawn beneath them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextShadow {
    pub offset_x: f32,
    pub offset_y: f32,
    pub blur_radius: f32,
    pub color: Color,
    /// Authored as `currentColor` (or with no color): `color` tracks the
    /// node's own `color`, including when the shadow is inherited.
    pub follows_color: bool,
}

impl TextShadow {
    pub const NONE: Self = Self {
        offset_x: 0.0,
        offset_y: 0.0,
        blur_radius: 0.0,
        color: Color::TRANSPARENT,
        follows_color: false,
    };

    /// The shared empty shadow list, so a style without shadows allocates none.
    pub fn empty_list() -> Arc<[TextShadow]> {
        static EMPTY: std::sync::LazyLock<Arc<[TextShadow]>> =
            std::sync::LazyLock::new(|| Arc::from([]));
        Arc::clone(&EMPTY)
    }

    pub fn paints(self) -> bool {
        self.color.a > 0
    }

    /// How far past the glyphs' ink, in logical pixels, a blur of this
    /// radius can reach. Bounds the Gaussian with sigma `0.58 * blur + 0.5`
    /// that the painter uses for shadow blurs, to three sigma.
    pub fn blur_extent(self) -> f32 {
        if self.blur_radius > 0.0 {
            self.blur_radius * 1.75 + 2.0
        } else {
            0.0
        }
    }
}

/// CSS `outline`: a solid ring `offset` outside the border box. It never
/// affects layout and follows the border radius, grown by the offset.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Outline {
    pub width: f32,
    pub offset: f32,
    pub color: Color,
}

impl Outline {
    pub const NONE: Self = Self {
        width: 0.0,
        offset: 0.0,
        color: Color::TRANSPARENT,
    };

    pub fn is_none(self) -> bool {
        self.width <= 0.0 || self.color.a == 0
    }

    /// How far the ring reaches outside the border box.
    pub fn extent(self) -> f32 {
        if self.is_none() {
            0.0
        } else {
            (self.offset + self.width).max(0.0)
        }
    }
}

impl Default for Outline {
    fn default() -> Self {
        Self::NONE
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum BackgroundPaint {
    #[default]
    None,
    Image(StyleImageSource),
    LinearGradient(StyleLinearGradient),
    MultiStopLinearGradient(Vec<Color>),
    /// An angle-directed, positioned or radial gradient. The plain
    /// `to bottom` forms keep the dedicated variants above so existing
    /// themes keep their render path; everything else lowers here.
    Gradient(StyleGradient),
}

impl BackgroundPaint {
    /// The colours a gradient runs through; empty for an image or no paint.
    pub fn stop_colors(&self) -> Vec<Color> {
        self.clone()
            .stop_colors_mut()
            .into_iter()
            .map(|color| *color)
            .collect()
    }

    fn stop_colors_mut(&mut self) -> Vec<&mut Color> {
        match self {
            Self::None | Self::Image(_) => Vec::new(),
            Self::LinearGradient(gradient) => vec![&mut gradient.from, &mut gradient.to],
            Self::MultiStopLinearGradient(colors) => colors.iter_mut().collect(),
            Self::Gradient(gradient) => {
                let stops = match &mut gradient.interpolation {
                    Some(interpolation) => &mut interpolation.stops,
                    None => &mut gradient.stops,
                };
                stops.iter_mut().map(|stop| &mut stop.color).collect()
            }
        }
    }

    fn set_stop_colors(&mut self, mask: u64, color: Color) {
        let mut stops = self.stop_colors_mut();
        let mut changed = false;
        for_each_bit(mask, |index| {
            if let Some(stop) = stops.get_mut(index) {
                changed |= **stop != color;
                **stop = color;
            }
        });
        if changed
            && let Self::Gradient(StyleGradient {
                stops,
                interpolation: Some(interpolation),
                ..
            }) = self
        {
            *stops = interpolation.method.lower_stops(&interpolation.stops);
        }
    }
}

/// One axis of `background-size`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum BackgroundLength {
    #[default]
    Auto,
    Px(f32),
    /// Percent of the background box along the same axis.
    Percent(f32),
}

impl BackgroundLength {
    fn from_css(token: &str) -> Option<Self> {
        if token == "auto" {
            return Some(Self::Auto);
        }
        let (number, make): (&str, fn(f32) -> Self) = match token.strip_suffix('%') {
            Some(number) => (number, Self::Percent),
            None => (token.strip_suffix("px").unwrap_or(token), Self::Px),
        };
        let value = number.trim().parse::<f32>().ok()?;
        (value.is_finite() && value >= 0.0).then(|| make(value))
    }
}

/// `background-size`. The initial `auto auto` draws an image at its own
/// size and a gradient over the whole box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BackgroundSize {
    Explicit {
        width: BackgroundLength,
        height: BackgroundLength,
    },
    Cover,
    Contain,
}

impl Default for BackgroundSize {
    fn default() -> Self {
        Self::Explicit {
            width: BackgroundLength::Auto,
            height: BackgroundLength::Auto,
        }
    }
}

impl BackgroundSize {
    /// `cover | contain | <length-percentage | auto>{1,2}`; one value sets the
    /// width and leaves the height `auto`. `None` for anything else.
    pub fn from_css(value: &str) -> Option<Self> {
        let tokens = value.split_whitespace().collect::<Vec<_>>();
        match tokens.as_slice() {
            ["cover"] => Some(Self::Cover),
            ["contain"] => Some(Self::Contain),
            [width] => Some(Self::Explicit {
                width: BackgroundLength::from_css(width)?,
                height: BackgroundLength::Auto,
            }),
            [width, height] => Some(Self::Explicit {
                width: BackgroundLength::from_css(width)?,
                height: BackgroundLength::from_css(height)?,
            }),
            _ => None,
        }
    }

    pub(super) fn scale_lengths(&mut self, factor: f32) {
        if let Self::Explicit { width, height } = self {
            for length in [width, height] {
                if let BackgroundLength::Px(px) = length {
                    *px *= factor;
                }
            }
        }
    }
}

impl std::hash::Hash for BackgroundLength {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match self {
            Self::Auto => 0_u8.hash(state),
            Self::Px(value) => (1_u8, value.to_bits()).hash(state),
            Self::Percent(value) => (2_u8, value.to_bits()).hash(state),
        }
    }
}

impl std::hash::Hash for BackgroundSize {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match self {
            Self::Explicit { width, height } => (0_u8, width, height).hash(state),
            Self::Cover => 1_u8.hash(state),
            Self::Contain => 2_u8.hash(state),
        }
    }
}

/// How `background-repeat` fills one axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BackgroundRepeatMode {
    #[default]
    Repeat,
    NoRepeat,
    /// Whole tiles only, the leftover space spread between them.
    Space,
    /// Tiles stretched or squeezed so a whole number fills the box.
    Round,
}

/// `background-repeat` per axis; the initial value repeats on both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct BackgroundRepeat {
    pub x: BackgroundRepeatMode,
    pub y: BackgroundRepeatMode,
}

impl BackgroundRepeat {
    /// `repeat-x | repeat-y | <mode>{1,2}`. `None` for anything else.
    pub fn from_css(value: &str) -> Option<Self> {
        let mode = |token: &str| match token {
            "repeat" => Some(BackgroundRepeatMode::Repeat),
            "no-repeat" => Some(BackgroundRepeatMode::NoRepeat),
            "space" => Some(BackgroundRepeatMode::Space),
            "round" => Some(BackgroundRepeatMode::Round),
            _ => None,
        };
        let tokens = value.split_whitespace().collect::<Vec<_>>();
        let (x, y) = match tokens.as_slice() {
            ["repeat-x"] => (BackgroundRepeatMode::Repeat, BackgroundRepeatMode::NoRepeat),
            ["repeat-y"] => (BackgroundRepeatMode::NoRepeat, BackgroundRepeatMode::Repeat),
            [both] => (mode(both)?, mode(both)?),
            [x, y] => (mode(x)?, mode(y)?),
            _ => return None,
        };
        Some(Self { x, y })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StyleImageSource {
    pub path: String,
}

/// One gradient colour stop with its resolved position as a fraction of the
/// gradient axis in `[0, 1]`. Unpinned stops take the CSS defaults (first 0,
/// last 1, middles evenly between their pinned neighbours), and positions at
/// or below a predecessor pin equal to it (the CSS hard-band rule).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradientStop {
    pub color: Color,
    pub position: f32,
}

/// The gradient axis: an angle-directed line for linear gradients, or a
/// shape/extent/centre triple for radial ones.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GradientGeometry {
    /// CSS angle: `0deg` points up, increasing clockwise.
    Linear { angle_degrees: f32 },
    Radial {
        shape: RadialShape,
        extent: RadialExtent,
        /// Centre as fractions of the box width/height.
        center: (f32, f32),
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RadialShape {
    #[default]
    Ellipse,
    Circle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RadialExtent {
    ClosestSide,
    ClosestCorner,
    FarthestSide,
    #[default]
    FarthestCorner,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StyleGradient {
    pub geometry: GradientGeometry,
    /// The stops the painter mixes linearly in sRGB. A gradient with an
    /// explicit interpolation method holds its lowered samples here.
    pub stops: Vec<GradientStop>,
    /// The method and stops as authored; `None` without a method.
    pub interpolation: Option<GradientInterpolation>,
}

/// `linear-gradient(in <method>, ...)`: what [`StyleGradient::stops`] was
/// lowered from. `currentColor` stops change after parsing, so the authored
/// stops stay available.
#[derive(Debug, Clone, PartialEq)]
pub struct GradientInterpolation {
    pub method: ColorInterpolation,
    pub stops: Vec<GradientStop>,
}

impl StyleGradient {
    pub fn new(
        geometry: GradientGeometry,
        stops: Vec<GradientStop>,
        method: ColorInterpolation,
    ) -> Self {
        if method == ColorInterpolation::Auto {
            return Self { geometry, stops, interpolation: None };
        }
        Self {
            geometry,
            stops: method.lower_stops(&stops),
            interpolation: Some(GradientInterpolation { method, stops }),
        }
    }
}

impl Default for StyleGradient {
    fn default() -> Self {
        Self {
            geometry: GradientGeometry::Linear {
                angle_degrees: 180.0,
            },
            stops: Vec::new(),
            interpolation: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StyleLinearGradient {
    pub from: Color,
    pub to: Color,
}

impl Default for StyleLinearGradient {
    fn default() -> Self {
        Self {
            from: Color::TRANSPARENT,
            to: Color::TRANSPARENT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisualFilter {
    pub blur_radius: f32,
    /// Set by `refract()`: the element samples the shell backdrop source
    /// instead of asking the compositor for blur (spec 04 §11). Declaring
    /// `refract(0px 0px)` paints the source unrefracted.
    pub refract: bool,
    /// `refract(<depth> <edge>)`: maximum displacement in logical pixels at the
    /// rim, and the width of the rim band it fades over.
    pub refract_depth: f32,
    pub refract_edge: f32,
    /// The exponent `k` of the bezel's height profile
    /// `h(u) = (1 - (1 - u)^k)^(1/k)`: 4 for `squircle` (the default), whose
    /// slope and bending gather at the outline, and 2 for `circle`, which
    /// bends across the whole bezel.
    pub refract_curve: f32,
    /// `dispersion(<px>)`: extra displacement of the red and blue channels at
    /// the rim, for chromatic fringing.
    pub dispersion: f32,
    /// `grain(<opacity>)`: strength of the procedural backdrop texture.
    pub grain: f32,
    /// `reflection(<amount>)`, 0 to 1: how strongly the bezel mirrors what
    /// lies just outside the pane and brightens its specular edge.
    pub reflection: f32,
    /// `saturate(<amount>)`: colour saturation of what the pane shows behind
    /// it; 1 leaves it unchanged and 0 is greyscale. `None` keeps the
    /// default, which lifts a wallpaper lens by half and leaves other panes.
    pub saturate: Option<f32>,
    /// `brightness(<amount>)`: gain on what the pane shows behind it, applied
    /// before a wallpaper lens compresses highlights. `None` keeps the
    /// default, 1.08 for a wallpaper lens and 1 for other panes.
    pub brightness: Option<f32>,
}

impl VisualFilter {
    pub const NONE: Self = Self {
        blur_radius: 0.0,
        refract: false,
        refract_depth: 0.0,
        refract_edge: 0.0,
        refract_curve: Self::SQUIRCLE,
        dispersion: 0.0,
        grain: 0.0,
        reflection: 0.0,
        saturate: None,
        brightness: None,
    };

    /// `refract(... squircle)`: a flat top with a steep outer edge.
    pub const SQUIRCLE: f32 = 4.0;
    /// `refract(... circle)`: a quarter-circle bezel, like a liquid drop.
    pub const CIRCLE: f32 = 2.0;

    pub const fn blur(blur_radius: f32) -> Self {
        Self {
            blur_radius,
            ..Self::NONE
        }
    }

    pub fn is_none(self) -> bool {
        self.blur_radius <= 0.0 && !self.has_refraction() && self.grain <= 0.0
    }

    /// Maximum logical sampling offset of the glass bezel, including chromatic dispersion.
    pub fn refraction_reach(self) -> f32 {
        if self.refract && self.refract_edge > 0.0 && self.refract_depth > 0.0 {
            // At the maximum slope (8), lateral travel is below 0.884 times the ray depth, which is at most 1.35 slab depths.
            let lens = 1.2 * self.refract_depth * (1.0 + 0.03 * self.dispersion);
            // A reflection reads up to twice the bezel width past the outline.
            if self.reflection > 0.0 {
                lens.max(2.0 * self.refract_edge + 4.0)
            } else {
                lens
            }
        } else {
            0.0
        }
    }

    /// Whether this backdrop declares a glass lens.
    pub fn has_refraction(self) -> bool {
        self.refract
    }

    /// The declared `(saturation, gain)` of what the pane shows, when
    /// `saturate()` or `brightness()` is declared; the undeclared one is 1.
    pub fn declared_tone(self) -> Option<(f32, f32)> {
        (self.saturate.is_some() || self.brightness.is_some())
            .then(|| (self.saturate.unwrap_or(1.0), self.brightness.unwrap_or(1.0)))
    }
}

impl Default for VisualFilter {
    fn default() -> Self {
        Self::NONE
    }
}

impl Transform2D {
    pub const IDENTITY: Self = Self {
        translate_x: 0.0,
        translate_y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        rotation: 0.0,
        skew_x: 0.0,
        skew_y: 0.0,
    };

    pub fn is_identity(&self) -> bool {
        *self == Self::IDENTITY
    }

    /// True when the transform only translates, so it does not pivot on the
    /// node's box.
    pub fn is_translation_only(&self) -> bool {
        self.scale_x == 1.0
            && self.scale_y == 1.0
            && self.rotation == 0.0
            && self.skew_x == 0.0
            && self.skew_y == 0.0
    }
}

impl Default for Transform2D {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// A single axis value for `transform-origin`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransformOriginValue {
    Percent(f32),
    Px(f32),
}

impl TransformOriginValue {
    pub fn resolve(&self, size: f32) -> f32 {
        match self {
            Self::Percent(p) => size * p / 100.0,
            Self::Px(v) => *v,
        }
    }
}

/// The CSS `transform-origin` property. Default is 50% 50% (center).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransformOrigin {
    pub x: TransformOriginValue,
    pub y: TransformOriginValue,
}

impl Default for TransformOrigin {
    fn default() -> Self {
        Self {
            x: TransformOriginValue::Percent(50.0),
            y: TransformOriginValue::Percent(50.0),
        }
    }
}

/// Independently authored CSS transition longhand lists.
///
/// The resolved [`ComputedStyle::transitions`] vector is the runtime form.
/// These source lists are retained separately so each longhand can be applied
/// in cascade order without losing values that were temporarily truncated by a
/// different `transition-property` list.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TransitionLonghands {
    /// `Some` of an empty list is an authored `none`.
    pub properties: Option<Vec<TransitionProperties>>,
    pub durations_ms: Option<Vec<u32>>,
    pub delays_ms: Option<Vec<u32>>,
    pub easings: Option<Vec<TransitionEasing>>,
}

impl TransitionLonghands {
    pub fn is_none(&self) -> bool {
        self.properties.as_ref().is_some_and(Vec::is_empty)
    }

    pub fn from_shorthand(entries: &[TransitionStyle]) -> Self {
        Self {
            properties: Some(entries.iter().map(|entry| entry.properties).collect()),
            durations_ms: Some(entries.iter().map(|entry| entry.duration_ms).collect()),
            delays_ms: Some(entries.iter().map(|entry| entry.delay_ms).collect()),
            easings: Some(entries.iter().map(|entry| entry.easing).collect()),
        }
    }

    /// Resolve the independent lists using CSS's repeat-shorter/truncate-
    /// longer list matching rule. The property list determines the number of
    /// transition entries whenever it is present; otherwise the longest
    /// authored longhand list does.
    pub fn resolve(&self) -> Vec<TransitionStyle> {
        let list_len = |len: usize| len.max(1);
        let property_len = self.properties.as_ref().map_or(0, |values| values.len());
        let duration_len = self.durations_ms.as_ref().map_or(0, |values| values.len());
        let delay_len = self.delays_ms.as_ref().map_or(0, |values| values.len());
        let easing_len = self.easings.as_ref().map_or(0, |values| values.len());
        let entry_count = if self.properties.is_some() {
            list_len(property_len)
        } else {
            list_len(
                property_len
                    .max(duration_len)
                    .max(delay_len)
                    .max(easing_len),
            )
        };

        (0..entry_count)
            .map(|index| TransitionStyle {
                properties: Self::value_at(
                    self.properties.as_ref(),
                    index,
                    TransitionProperties::none(),
                ),
                duration_ms: Self::value_at(self.durations_ms.as_ref(), index, 0),
                delay_ms: Self::value_at(self.delays_ms.as_ref(), index, 0),
                easing: Self::value_at(self.easings.as_ref(), index, TransitionEasing::EaseOut),
            })
            .collect()
    }

    fn value_at<T: Copy>(values: Option<&Vec<T>>, index: usize, default: T) -> T {
        values
            .filter(|values| !values.is_empty())
            .map(|values| values[index % values.len()])
            .unwrap_or(default)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Hash)]
pub struct TransitionStyle {
    pub duration_ms: u32,
    pub delay_ms: u32,
    pub easing: TransitionEasing,
    pub properties: TransitionProperties,
}

#[derive(Debug, Clone, PartialEq, Hash)]
pub struct AnimationStyle {
    pub name: Option<String>,
    pub duration_ms: u32,
    pub delay_ms: u32,
    pub easing: TransitionEasing,
    pub iteration_count: AnimationIterationCount,
    pub direction: AnimationDirection,
    pub fill_mode: AnimationFillMode,
    pub play_state: AnimationPlayState,
}

impl Default for AnimationStyle {
    fn default() -> Self {
        Self {
            name: None,
            duration_ms: 0,
            delay_ms: 0,
            easing: TransitionEasing::EaseOut,
            iteration_count: AnimationIterationCount::Number(1),
            direction: AnimationDirection::Normal,
            fill_mode: AnimationFillMode::None,
            play_state: AnimationPlayState::Running,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnimationIterationCount {
    Number(u32),
    Infinite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnimationDirection {
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnimationFillMode {
    None,
    Forwards,
    Backwards,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnimationPlayState {
    Running,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const TRANSPARENT: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };
    pub const WHITE: Self = Self {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
    pub const BLACK: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };

    pub fn from_hex(hex: &str) -> Option<Self> {
        let hex = hex.strip_prefix('#')?;
        if !hex.is_ascii() {
            return None;
        }
        match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some(Self { r, g, b, a: 255 })
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(Self { r, g, b, a: 255 })
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
                Some(Self { r, g, b, a })
            }
            _ => None,
        }
    }

    /// Parse a context-independent theme CSS color into sRGB channels.
    pub fn from_css(value: &str) -> Option<Self> {
        // Preserve channel rounding for existing authored hex/rgb values.
        Self::from_legacy_css(value).or_else(|| {
            let [r, g, b, a] = mesh_core_theme::css::parse_color_rgba(value)?;
            Some(Self { r, g, b, a })
        })
    }

    fn from_legacy_css(value: &str) -> Option<Self> {
        let value = value.trim();
        if let Some(color) = Self::from_hex(value) {
            return Some(color);
        }
        match value {
            "transparent" => return Some(Self::TRANSPARENT),
            "black" => return Some(Self::BLACK),
            "white" => return Some(Self::WHITE),
            _ => {}
        }

        let (body, has_alpha) = if let Some(body) = value
            .strip_prefix("rgba(")
            .and_then(|value| value.strip_suffix(')'))
        {
            (body, true)
        } else if let Some(body) = value
            .strip_prefix("rgb(")
            .and_then(|value| value.strip_suffix(')'))
        {
            (body, false)
        } else {
            return None;
        };
        let parts = body.split(',').map(str::trim).collect::<Vec<_>>();
        if parts.len() != if has_alpha { 4 } else { 3 } {
            return None;
        }
        let channel = |value: &str| -> Option<u8> {
            if let Some(percent) = value.strip_suffix('%') {
                return Some((percent.parse::<f32>().ok()?.clamp(0.0, 100.0) * 2.55).round() as u8);
            }
            Some(value.parse::<f32>().ok()?.clamp(0.0, 255.0).round() as u8)
        };
        let alpha = if has_alpha {
            let value = parts[3];
            let unit = if let Some(percent) = value.strip_suffix('%') {
                percent.parse::<f32>().ok()? / 100.0
            } else {
                value.parse::<f32>().ok()?
            };
            (unit.clamp(0.0, 1.0) * 255.0).round() as u8
        } else {
            255
        };
        Some(Self {
            r: channel(parts[0])?,
            g: channel(parts[1])?,
            b: channel(parts[2])?,
            a: alpha,
        })
    }

    pub fn from_token(value: &TokenValue) -> Option<Self> {
        match value {
            TokenValue::String(s) => Self::from_css(s),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Display {
    Flex,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Visibility {
    #[default]
    Visible,
    Hidden,
    Collapse,
}

/// Whether an element can be the target of pointer input. A `None` element is
/// skipped by hit testing, so the pointer reaches what it covers; its
/// descendants still receive input when they set `auto`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PointerEvents {
    Auto,
    None,
}

macro_rules! cursor_keywords {
    ($($variant:ident => $css:literal),* $(,)?) => {
        /// A CSS `cursor` keyword. `Auto` keeps the shell's choice: a pointer
        /// over interactive targets, the default arrow elsewhere. The other
        /// names are the CSS keywords, which the Wayland cursor-shape protocol
        /// shares.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Cursor {
            $($variant),*
        }

        impl Cursor {
            pub fn from_css(value: &str) -> Option<Self> {
                match value.trim() {
                    $($css => Some(Self::$variant),)*
                    _ => None,
                }
            }

            pub fn css_name(self) -> &'static str {
                match self {
                    $(Self::$variant => $css),*
                }
            }
        }
    };
}

cursor_keywords! {
    Auto => "auto",
    Default => "default",
    ContextMenu => "context-menu",
    Help => "help",
    Pointer => "pointer",
    Progress => "progress",
    Wait => "wait",
    Cell => "cell",
    Crosshair => "crosshair",
    Text => "text",
    VerticalText => "vertical-text",
    Alias => "alias",
    Copy => "copy",
    Move => "move",
    NoDrop => "no-drop",
    NotAllowed => "not-allowed",
    Grab => "grab",
    Grabbing => "grabbing",
    EResize => "e-resize",
    NResize => "n-resize",
    NeResize => "ne-resize",
    NwResize => "nw-resize",
    SResize => "s-resize",
    SeResize => "se-resize",
    SwResize => "sw-resize",
    WResize => "w-resize",
    EwResize => "ew-resize",
    NsResize => "ns-resize",
    NeswResize => "nesw-resize",
    NwseResize => "nwse-resize",
    ColResize => "col-resize",
    RowResize => "row-resize",
    AllScroll => "all-scroll",
    ZoomIn => "zoom-in",
    ZoomOut => "zoom-out",
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlexDirection {
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JustifyContent {
    Start,
    End,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AlignItems {
    Start,
    End,
    Center,
    Stretch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontStyle {
    Normal,
    Italic,
}

/// `text-transform`: the case mapping a text node's content takes before
/// shaping, so it changes the measured width as well as the paint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum TextTransform {
    #[default]
    None,
    Uppercase,
    Lowercase,
    Capitalize,
}

impl TextTransform {
    pub fn parse(value: &str) -> Self {
        match value.trim() {
            "uppercase" => Self::Uppercase,
            "lowercase" => Self::Lowercase,
            "capitalize" => Self::Capitalize,
            _ => Self::None,
        }
    }

    /// The transformed text; borrowed when nothing changes.
    pub fn apply<'a>(self, text: &'a str) -> std::borrow::Cow<'a, str> {
        use std::borrow::Cow;
        match self {
            Self::None => Cow::Borrowed(text),
            Self::Uppercase => Cow::Owned(text.to_uppercase()),
            Self::Lowercase => Cow::Owned(text.to_lowercase()),
            Self::Capitalize => {
                let mut out = String::with_capacity(text.len());
                let mut at_word_start = true;
                for character in text.chars() {
                    if at_word_start && character.is_alphanumeric() {
                        out.extend(character.to_uppercase());
                    } else {
                        out.push(character);
                    }
                    at_word_start = !character.is_alphanumeric() && character != '\'';
                }
                Cow::Owned(out)
            }
        }
    }
}

/// Lower a CSS `font-feature-settings` value (`"tnum"`, `"tnum", "zero" 0`,
/// `normal`) to the `font-features` attribute form (`tnum,zero=0`).
pub fn parse_font_feature_settings(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() || value == "normal" {
        return String::new();
    }
    value
        .split(',')
        .filter_map(|entry| {
            let mut parts = entry.split_whitespace();
            let tag = parts.next()?.trim_matches(|quote| quote == '"' || quote == '\'');
            if tag.is_empty() {
                return None;
            }
            Some(match parts.next() {
                Some("on") | None => tag.to_owned(),
                Some("off") => format!("{tag}=0"),
                Some(setting) => format!("{tag}={setting}"),
            })
        })
        .collect::<Vec<_>>()
        .join(",")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum TextDirection {
    #[default]
    Ltr,
    Rtl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TextOverflow {
    #[default]
    Clip,
    Ellipsis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WhiteSpace {
    #[default]
    Normal,
    Nowrap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BorderStyle {
    #[default]
    Solid,
    Dashed,
    Dotted,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ObjectFit {
    #[default]
    Fill,
    Contain,
    Cover,
    None,
    ScaleDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlexWrap {
    NoWrap,
    Wrap,
    WrapReverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AlignSelf {
    Auto,
    Start,
    End,
    Center,
    Stretch,
    Baseline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Position {
    #[default]
    Static,
    Relative,
    Absolute,
    Fixed,
}

/// CSS `mix-blend-mode`: how an element's own painting is composited with the
/// content already behind it. Only the modes the painter backend implements are
/// represented; unknown values resolve to `Normal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
}

/// A gradient alpha mask. Stop positions keep their
/// authored percentage and length parts because a length resolves against
/// the gradient line, whose size is known only at paint time.
#[derive(Debug, Clone, PartialEq)]
pub struct MaskImage {
    pub geometry: GradientGeometry,
    pub stops: Vec<MaskStop>,
}

/// One mask stop. Only the colour's alpha masks; `position` is
/// `fraction × line length + px`, or `None` when the stop is unpinned.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaskStop {
    pub color: Color,
    pub position: Option<MaskStopPosition>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaskStopPosition {
    pub fraction: f32,
    pub px: f32,
}

impl MaskImage {
    /// The stops' alphas and positions as fractions of a gradient line
    /// `line_length` long, with the CSS stop fix-up applied: an unpinned
    /// first stop takes 0 and last takes 1, unpinned middles space evenly
    /// between pinned neighbours, and a position below its predecessor's
    /// takes the predecessor's. Positions may lie outside `[0, 1]`.
    pub fn resolved_stops(&self, line_length: f32) -> Vec<(f32, f32)> {
        let count = self.stops.len();
        if count == 0 {
            return Vec::new();
        }
        let length = line_length.max(f32::EPSILON);
        let mut positions: Vec<Option<f32>> = self
            .stops
            .iter()
            .map(|stop| {
                stop.position
                    .map(|position| position.fraction + position.px / length)
            })
            .collect();
        positions[0] = Some(positions[0].unwrap_or(0.0));
        if count > 1 {
            positions[count - 1] = Some(positions[count - 1].unwrap_or(1.0));
        }
        let mut index = 1;
        while index + 1 < count {
            if positions[index].is_some() {
                index += 1;
                continue;
            }
            let start = index - 1;
            let mut end = index;
            while positions[end + 1].is_none() {
                end += 1;
            }
            let from = positions[start].unwrap_or(0.0);
            let to = positions[end + 1].unwrap_or(1.0);
            let span = (end + 1 - start) as f32;
            for (offset, position) in positions[index..=end].iter_mut().enumerate() {
                *position = Some(from + (to - from) * ((offset + 1) as f32 / span));
            }
            index = end + 1;
        }
        let mut previous = f32::NEG_INFINITY;
        self.stops
            .iter()
            .zip(positions)
            .map(|(stop, position)| {
                let position = position.unwrap_or(0.0).max(previous);
                previous = position;
                (f32::from(stop.color.a) / 255.0, position)
            })
            .collect()
    }

    pub(crate) fn scale_lengths(&mut self, factor: f32) {
        for stop in &mut self.stops {
            if let Some(position) = &mut stop.position {
                position.px *= factor;
            }
        }
    }
}

impl std::hash::Hash for MaskImage {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::mem::discriminant(&self.geometry).hash(state);
        match self.geometry {
            GradientGeometry::Linear { angle_degrees } => angle_degrees.to_bits().hash(state),
            GradientGeometry::Radial { shape, extent, center } => {
                (shape, extent, center.0.to_bits(), center.1.to_bits()).hash(state);
            }
        }
        self.stops.len().hash(state);
        for stop in &self.stops {
            stop.color.a.hash(state);
            stop.position
                .map(|position| (position.fraction.to_bits(), position.px.to_bits()))
                .hash(state);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AlignContent {
    Start,
    End,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
    Stretch,
}
