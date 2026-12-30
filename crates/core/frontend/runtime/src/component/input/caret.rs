//! Pointer placement of a text field's caret.

use super::*;
use mesh_core_elements::{Prop, TextMeasureContext, TextMeasureRevisions};

/// Width the painter gives a caret whose `::caret` part sets none.
const DEFAULT_CARET_WIDTH: f32 = 2.0;

impl FrontendSurfaceComponent {
    /// Move the caret of the field `node` to the caret stop nearest the
    /// surface coordinate `x`. `left` is the field's left edge. `extend`
    /// keeps the other end of the selection where it is, starting one at the
    /// current caret when there is none. `scrolled` says whether the last
    /// paint showed the field focused, which is when a value wider than the
    /// field is scrolled to its caret.
    pub(super) fn place_input_caret_at(
        &mut self,
        node: &WidgetNode,
        left: f32,
        x: f32,
        extend: bool,
        scrolled: bool,
    ) {
        if self.input_preedits.contains_key(&node.id) {
            return;
        }
        self.ensure_input_value_seeded(node);
        let state = self.input_behavior_state(node.id);
        let value = state.value;
        let masked = node.is_masked_input();
        // A masked field paints one mask character per scalar, so the mask
        // is measured and each scalar is a stop.
        let stops: Vec<usize> = if masked {
            value
                .char_indices()
                .map(|(index, _)| index)
                .chain([value.len()])
                .collect()
        } else {
            mesh_core_interaction::caret_stops(value)
        };
        let display = if masked {
            std::borrow::Cow::Owned("*".repeat(stops.len() - 1))
        } else {
            std::borrow::Cow::Borrowed(value)
        };
        let display_offset = |stop: usize| if masked { stop } else { stops[stop] };

        let style = &node.computed_style;
        let language = node.attributes.get(Prop::Lang).map_or("", String::as_str);
        let width_to = |stop: usize| {
            SharedTextMeasurer
                .measure_text_context(&TextMeasureContext {
                    text: &display[..display_offset(stop)],
                    font_family: &style.font_family,
                    font_size: style.used_font_size(),
                    font_weight: style.font_weight,
                    font_style: style.font_style,
                    letter_spacing: style.letter_spacing,
                    line_height: style.used_line_height(),
                    text_direction: style.text_direction,
                    white_space: style.white_space,
                    max_lines: None,
                    language,
                    shaping_features: node.shaping_features(),
                    max_width: None,
                    revisions: TextMeasureRevisions::default(),
                })
                .0
        };

        let inset = style.padding.plus(style.border_width);
        let content_width = (node.layout.width - inset.horizontal()).max(0.0);
        let last = stops.len() - 1;
        let scroll = if scrolled && width_to(last) > content_width {
            let caret_stop = stops
                .iter()
                .rposition(|stop| *stop <= state.cursor_byte)
                .unwrap_or(0);
            let caret_width = style
                .paint_parts
                .get("caret")
                .and_then(|part| match part.width {
                    mesh_core_elements::Dimension::Px(width) => Some(width.max(1.0)),
                    _ => None,
                })
                .unwrap_or(DEFAULT_CARET_WIDTH);
            (width_to(caret_stop) + caret_width - content_width).max(0.0)
        } else {
            0.0
        };
        let target = x - left - inset.left + scroll;

        // Prefix widths grow with the stop, so bisect for the last stop at or
        // before the pointer, then take whichever neighbour is nearer.
        let (mut low, mut high) = (0, last);
        while low < high {
            let middle = (low + high).div_ceil(2);
            if width_to(middle) <= target {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        if low < last && target - width_to(low) > width_to(low + 1) - target {
            low += 1;
        }
        let cursor = stops[low];

        let anchor = extend
            .then(|| state.selection_anchor_byte.unwrap_or(state.cursor_byte))
            .filter(|anchor| *anchor != cursor);
        if state.cursor_byte == cursor
            && state.selection_anchor_byte == anchor
            && self.input_cursors.contains_key(&node.id)
        {
            return;
        }
        self.input_cursors.insert(node.id, cursor);
        self.set_input_selection_anchor(node.id, anchor);
        self.invalidate_text_state();
    }
}
