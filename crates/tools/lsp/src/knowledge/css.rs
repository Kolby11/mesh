pub struct CssProp {
    pub name: &'static str,
    pub description: &'static str,
    pub values: &'static [&'static str],
}

/// The complete set of CSS properties supported by `mesh-core-elements`'s `apply_declaration`.
/// Do NOT suggest properties not in this list — unsupported properties produce style diagnostics
/// and would mislead component authors.
pub static CSS_PROPERTIES: &[CssProp] = &[
    // Color / typography
    CssProp {
        name: "background",
        description: "Background color.",
        values: &["transparent", "var()"],
    },
    CssProp {
        name: "background-color",
        description: "Background color (alias for background).",
        values: &["transparent", "var()"],
    },
    CssProp {
        name: "color",
        description: "Text color.",
        values: &["transparent", "var()"],
    },
    CssProp {
        name: "border-color",
        description: "Border color: one to four colors in top, right, bottom, left order.",
        values: &["transparent", "var()"],
    },
    CssProp {
        name: "border-top-color",
        description: "Top border color.",
        values: &["transparent", "var()"],
    },
    CssProp {
        name: "border-right-color",
        description: "Right border color.",
        values: &["transparent", "var()"],
    },
    CssProp {
        name: "border-bottom-color",
        description: "Bottom border color.",
        values: &["transparent", "var()"],
    },
    CssProp {
        name: "border-left-color",
        description: "Left border color.",
        values: &["transparent", "var()"],
    },
    CssProp {
        name: "border",
        description: "Practical border shorthand: width, style keyword, color.",
        values: &["none", "1px solid var(--color-outline)"],
    },
    CssProp {
        name: "border-top",
        description: "Top border shorthand: width, style keyword, color for that side only.",
        values: &["none", "1px solid var(--color-outline)"],
    },
    CssProp {
        name: "border-right",
        description: "Right border shorthand: width, style keyword, color for that side only.",
        values: &["none", "1px solid var(--color-outline)"],
    },
    CssProp {
        name: "border-bottom",
        description: "Bottom border shorthand: width, style keyword, color for that side only.",
        values: &["none", "1px solid var(--color-outline)"],
    },
    CssProp {
        name: "border-left",
        description: "Left border shorthand: width, style keyword, color for that side only.",
        values: &["none", "1px solid var(--color-outline)"],
    },
    CssProp {
        name: "font",
        description: "Practical font shorthand.",
        values: &["italic 600 16px/1.4 Inter"],
    },
    CssProp {
        name: "font-size",
        description: "Font size in px or variable reference.",
        values: &["var()"],
    },
    CssProp {
        name: "font-weight",
        description: "Font weight (400, 500, 700, 900).",
        values: &["400", "500", "700", "900"],
    },
    CssProp {
        name: "font-family",
        description: "Font family name.",
        values: &[],
    },
    CssProp {
        name: "font-style",
        description: "Font style.",
        values: &["normal", "italic"],
    },
    CssProp {
        name: "letter-spacing",
        description: "Extra space after each character: px, or em, ch or ex of the font.",
        values: &[],
    },
    CssProp {
        name: "text-transform",
        description: "Case mapping applied before the text is shaped and measured; inherited.",
        values: &["none", "uppercase", "lowercase", "capitalize"],
    },
    CssProp {
        name: "font-feature-settings",
        description: "OpenType features such as \"tnum\" or \"tnum\", \"zero\"; inherited. The font-features attribute wins when both are set.",
        values: &["normal", "\"tnum\"", "\"zero\"", "\"liga\" 0"],
    },
    CssProp {
        name: "font-size-adjust",
        description: "Draw text at the size whose x-height is this share of font-size, whatever the font; inherited.",
        values: &["none", "0.5"],
    },
    CssProp {
        name: "text-shadow",
        description: "Comma-separated text shadows: offset-x offset-y [blur] [color]; inherited.",
        values: &["none"],
    },
    CssProp {
        name: "text-overflow",
        description: "Text truncation behavior.",
        values: &["clip", "ellipsis"],
    },
    CssProp {
        name: "line-clamp",
        description: "Wrap to at most N lines; the last kept line ends in an ellipsis.",
        values: &["none"],
    },
    CssProp {
        name: "-webkit-line-clamp",
        description: "Alias of line-clamp.",
        values: &["none"],
    },
    CssProp {
        name: "line-height",
        description: "Line height multiplier or px.",
        values: &[],
    },
    CssProp {
        name: "text-align",
        description: "Text alignment.",
        values: &["left", "center", "right"],
    },
    CssProp {
        name: "object-fit",
        description: "How an <image> scales and crops inside its box.",
        values: &["fill", "contain", "cover", "none", "scale-down"],
    },
    // Box model
    CssProp {
        name: "padding",
        description: "Padding on all sides.",
        values: &[],
    },
    CssProp {
        name: "padding-top",
        description: "Top padding.",
        values: &[],
    },
    CssProp {
        name: "padding-right",
        description: "Right padding.",
        values: &[],
    },
    CssProp {
        name: "padding-bottom",
        description: "Bottom padding.",
        values: &[],
    },
    CssProp {
        name: "padding-left",
        description: "Left padding.",
        values: &[],
    },
    CssProp {
        name: "padding-inline",
        description: "Left + right padding (horizontal).",
        values: &[],
    },
    CssProp {
        name: "padding-block",
        description: "Top + bottom padding (vertical).",
        values: &[],
    },
    CssProp {
        name: "padding-x",
        description: "Left + right padding (horizontal alias).",
        values: &[],
    },
    CssProp {
        name: "padding-y",
        description: "Top + bottom padding (vertical alias).",
        values: &[],
    },
    CssProp {
        name: "margin",
        description: "Margin on all sides.",
        values: &[],
    },
    CssProp {
        name: "margin-top",
        description: "Top margin.",
        values: &[],
    },
    CssProp {
        name: "margin-right",
        description: "Right margin.",
        values: &[],
    },
    CssProp {
        name: "margin-bottom",
        description: "Bottom margin.",
        values: &[],
    },
    CssProp {
        name: "margin-left",
        description: "Left margin.",
        values: &[],
    },
    CssProp {
        name: "margin-inline",
        description: "Left + right margin (horizontal).",
        values: &[],
    },
    CssProp {
        name: "margin-block",
        description: "Top + bottom margin (vertical).",
        values: &[],
    },
    CssProp {
        name: "margin-x",
        description: "Left + right margin (horizontal alias).",
        values: &[],
    },
    CssProp {
        name: "margin-y",
        description: "Top + bottom margin (vertical alias).",
        values: &[],
    },
    CssProp {
        name: "open-origin",
        description: "Where a surface or popover opens from and closes to: the element that opened it, or none for authored styles alone.",
        values: &["trigger", "none"],
    },
    CssProp {
        name: "exclusive-zone",
        description: "Reserve the root's measured border box at the anchored layer edge, or use none for an overlay.",
        values: &["auto", "none"],
    },
    CssProp {
        name: "width",
        description: "Element width (px, %, auto).",
        values: &["auto", "100%"],
    },
    CssProp {
        name: "height",
        description: "Element height (px, %, auto).",
        values: &["auto", "100%"],
    },
    CssProp {
        name: "min-width",
        description: "Minimum width (px, %, auto, none).",
        values: &["auto", "none", "100%"],
    },
    CssProp {
        name: "max-width",
        description: "Maximum width (px, %, auto, none).",
        values: &["auto", "none", "100%"],
    },
    CssProp {
        name: "min-height",
        description: "Minimum height (px, %, auto, none).",
        values: &["auto", "none", "100%"],
    },
    CssProp {
        name: "max-height",
        description: "Maximum height (px, %, auto, none).",
        values: &["auto", "none", "100%"],
    },
    // Border / radius
    CssProp {
        name: "border-radius",
        description: "Corner radius for all corners.",
        values: &[],
    },
    CssProp {
        name: "border-top-left-radius",
        description: "Top-left corner radius.",
        values: &[],
    },
    CssProp {
        name: "border-top-right-radius",
        description: "Top-right corner radius.",
        values: &[],
    },
    CssProp {
        name: "border-bottom-right-radius",
        description: "Bottom-right corner radius.",
        values: &[],
    },
    CssProp {
        name: "border-bottom-left-radius",
        description: "Bottom-left corner radius.",
        values: &[],
    },
    CssProp {
        name: "border-width",
        description: "Border width on all sides.",
        values: &[],
    },
    CssProp {
        name: "border-top-width",
        description: "Top border width.",
        values: &[],
    },
    CssProp {
        name: "border-right-width",
        description: "Right border width.",
        values: &[],
    },
    CssProp {
        name: "border-bottom-width",
        description: "Bottom border width.",
        values: &[],
    },
    CssProp {
        name: "border-left-width",
        description: "Left border width.",
        values: &[],
    },
    // Opacity
    CssProp {
        name: "opacity",
        description: "Opacity (0.0 = invisible, 1.0 = fully visible).",
        values: &["0", "0.5", "1"],
    },
    CssProp {
        name: "mask-image",
        description: "Alpha mask over the element and its descendants: none or one linear-gradient() or radial-gradient() whose stops take %, px or calc(% ± px).",
        values: &["none", "linear-gradient()", "radial-gradient()"],
    },
    CssProp {
        name: "scroll-fade",
        description: "Fades a scroll container's edges over this length, only where content is scrolled past them.",
        values: &["none", "24px"],
    },
    CssProp {
        name: "scrollbar-gutter",
        description: "Reserves layout space for scrollbars (`auto` overlays without taking width; `stable` reserves the scrollbar extent on the bar edge; `stable both-edges` reserves it symmetrically on both edges). Defaults to `var(--scrollbar-gutter)`.",
        values: &["auto", "stable", "stable both-edges"],
    },
    // Flexbox layout
    CssProp {
        name: "display",
        description: "Display mode.",
        values: &["flex", "none"],
    },
    CssProp {
        name: "visibility",
        description: "Visibility-like behavior; hidden/collapse map to opacity 0.",
        values: &["visible", "hidden", "collapse"],
    },
    CssProp {
        name: "pointer-events",
        description: "Whether the element can be a pointer target; `none` lets input reach what it covers. Inherited; `auto` re-enables descendants.",
        values: &["auto", "none"],
    },
    CssProp {
        name: "cursor",
        description: "Pointer cursor shape over the element and its descendants; `auto` keeps the shell's choice.",
        values: &[
            "auto", "default", "pointer", "text", "move", "grab", "grabbing", "not-allowed",
            "crosshair", "wait", "progress", "help", "ew-resize", "ns-resize", "nesw-resize",
            "nwse-resize", "col-resize", "row-resize", "zoom-in", "zoom-out",
        ],
    },
    CssProp {
        name: "direction",
        description: "Text direction.",
        values: &["ltr", "rtl"],
    },
    CssProp {
        name: "flex-direction",
        description: "Main axis direction.",
        values: &["row", "column", "row-reverse", "column-reverse"],
    },
    CssProp {
        name: "flex-wrap",
        description: "Whether items wrap to the next line.",
        values: &["nowrap", "wrap", "wrap-reverse"],
    },
    CssProp {
        name: "flex-grow",
        description: "Flex grow factor.",
        values: &["0", "1"],
    },
    CssProp {
        name: "flex-shrink",
        description: "Flex shrink factor.",
        values: &["0", "1"],
    },
    CssProp {
        name: "flex-basis",
        description: "Initial main size before flex calculation.",
        values: &["auto", "0"],
    },
    CssProp {
        name: "flex",
        description: "Shorthand: flex-grow, flex-shrink, flex-basis.",
        values: &["none", "auto", "1"],
    },
    CssProp {
        name: "justify-content",
        description: "Alignment along the main axis.",
        values: &[
            "start",
            "center",
            "end",
            "space-between",
            "space-around",
            "space-evenly",
            "flex-start",
            "flex-end",
        ],
    },
    CssProp {
        name: "align-items",
        description: "Alignment along the cross axis.",
        values: &[
            "stretch",
            "center",
            "start",
            "end",
            "flex-start",
            "flex-end",
        ],
    },
    CssProp {
        name: "align-self",
        description: "Override align-items for a single child.",
        values: &["auto", "stretch", "center", "start", "end", "baseline"],
    },
    CssProp {
        name: "align-content",
        description: "Multi-line alignment.",
        values: &[
            "stretch",
            "center",
            "start",
            "end",
            "space-between",
            "space-around",
            "space-evenly",
        ],
    },
    CssProp {
        name: "gap",
        description: "Gap between flex children: one or two lengths (row, column) in px or em of the node's font size.",
        values: &[],
    },
    CssProp {
        name: "column-gap",
        description: "Horizontal gap between flex children, in px or em of the node's font size.",
        values: &[],
    },
    CssProp {
        name: "row-gap",
        description: "Gap alias for Phase 8 flex layout.",
        values: &[],
    },
    CssProp {
        name: "gap-x",
        description: "Gap alias for Phase 8 flex layout.",
        values: &[],
    },
    // Overflow
    CssProp {
        name: "overflow",
        description: "Clip or scroll overflowing content.",
        values: &["visible", "hidden", "auto", "scroll"],
    },
    CssProp {
        name: "overflow-x",
        description: "Horizontal overflow behavior.",
        values: &["visible", "hidden", "auto", "scroll"],
    },
    CssProp {
        name: "overflow-y",
        description: "Vertical overflow behavior.",
        values: &["visible", "hidden", "auto", "scroll"],
    },
    // Positioning
    CssProp {
        name: "position",
        description: "Positioning scheme.",
        values: &["static", "relative", "absolute"],
    },
    CssProp {
        name: "z-index",
        description: "Stacking order for overlapping elements.",
        values: &["0", "1", "10", "100"],
    },
    CssProp {
        name: "top",
        description: "Inset from top edge (for position: absolute).",
        values: &[],
    },
    CssProp {
        name: "right",
        description: "Inset from right edge (for position: absolute).",
        values: &[],
    },
    CssProp {
        name: "bottom",
        description: "Inset from bottom edge (for position: absolute).",
        values: &[],
    },
    CssProp {
        name: "left",
        description: "Inset from left edge (for position: absolute).",
        values: &[],
    },
    CssProp {
        name: "inset",
        description: "Inset on all sides (for position: absolute).",
        values: &[],
    },
    // Transition
    CssProp {
        name: "color-interpolation-method",
        description: "Color space transitions and keyframes on this element mix colors in.",
        values: &[
            "auto",
            "in srgb",
            "in oklab",
            "in oklch",
            "in oklch longer hue",
            "in oklch increasing hue",
            "in oklch decreasing hue",
        ],
    },
    CssProp {
        name: "transition",
        description: "Shorthand for all transition properties.",
        values: &[],
    },
    CssProp {
        name: "transition-duration",
        description: "Duration of the transition (e.g. 200ms).",
        values: &["0ms", "100ms", "200ms", "300ms"],
    },
    CssProp {
        name: "transition-delay",
        description: "Delay before the transition starts.",
        values: &["0ms"],
    },
    CssProp {
        name: "transition-timing-function",
        description: "Easing curve for the transition.",
        values: &["linear", "ease", "ease-in", "ease-out", "ease-in-out"],
    },
    CssProp {
        name: "transition-property",
        description: "Which CSS properties transition.",
        values: &[
            "all",
            "opacity",
            "background-color",
            "color",
            "border-color",
            "border-radius",
        ],
    },
    CssProp {
        name: "animation",
        description: "Practical animation shorthand stored as metadata only.",
        values: &[],
    },
    CssProp {
        name: "animation-name",
        description: "Animation name metadata.",
        values: &["none"],
    },
    CssProp {
        name: "animation-duration",
        description: "Animation duration metadata.",
        values: &["0ms", "150ms", "300ms"],
    },
    CssProp {
        name: "animation-delay",
        description: "Animation delay metadata.",
        values: &["0ms"],
    },
    CssProp {
        name: "animation-timing-function",
        description: "Animation easing metadata.",
        values: &["linear", "ease", "ease-in", "ease-out", "ease-in-out"],
    },
    CssProp {
        name: "animation-iteration-count",
        description: "Animation iteration metadata.",
        values: &["1", "2", "infinite"],
    },
    CssProp {
        name: "animation-direction",
        description: "Animation direction metadata.",
        values: &["normal", "reverse", "alternate", "alternate-reverse"],
    },
    CssProp {
        name: "animation-fill-mode",
        description: "Animation fill mode metadata.",
        values: &["none", "forwards", "backwards", "both"],
    },
    CssProp {
        name: "animation-play-state",
        description: "Animation play state metadata.",
        values: &["running", "paused"],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn property_names() -> Vec<&'static str> {
        CSS_PROPERTIES
            .iter()
            .map(|property| property.name)
            .collect()
    }

    #[test]
    fn css_completion_includes_phase_8_shorthands() {
        let names = property_names();
        for property in [
            "border",
            "padding",
            "margin",
            "open-origin",
            "exclusive-zone",
            "font",
            "flex",
            "overflow",
            "inset",
        ] {
            assert!(names.contains(&property), "{property}");
        }
    }

    #[test]
    fn css_completion_includes_animation_declarations() {
        let names = property_names();
        for property in [
            "animation",
            "animation-name",
            "animation-duration",
            "animation-timing-function",
            "animation-play-state",
        ] {
            assert!(names.contains(&property), "{property}");
        }
    }

    #[test]
    fn css_completion_does_not_include_grid_or_transform() {
        let names = property_names();
        assert!(!names.contains(&"display: grid"));
        assert!(!names.contains(&"grid-template-columns"));
        assert!(!names.contains(&"transform"));
    }
}
