//! The card a component is replaced with when it fails.
//!
//! It names the component in human terms, gives the one line that says what
//! broke and points at Settings → Diagnostics, where the `mesh.diagnostics`
//! service lists the full record. The technical message stays in the
//! diagnostic record and the log; the card never shows instance keys or
//! containment policy.
//!
//! Where the host has less room than the card needs, a bar slot for example,
//! the card shows its title on one line. The room is known only after layout,
//! so [`super::rendering`] lays the full card out first and [`ErrorCards`]
//! collapses the ones that did not fit before a second pass.

use mesh_core_elements::style::{AlignItems, Display, Edges, Overflow, Position};
use mesh_core_elements::{Dimension, NodeId, Prop, WidgetNode};
use std::collections::{HashMap, HashSet};

/// Widest the card may grow; it shrinks with its host below this.
pub(super) const ERROR_PLACEHOLDER_MAX_WIDTH: f32 = 420.0;
/// Tallest the card may grow, enough for a title, three cause lines and a hint.
pub(super) const ERROR_PLACEHOLDER_MAX_HEIGHT: f32 = 132.0;
/// One line of cause text (12px at a 1.34 line height, rounded up); the cause
/// is clipped to three lines.
pub(super) const ERROR_PLACEHOLDER_CAUSE_LINE_HEIGHT: f32 = 16.5;
pub(super) const ERROR_PLACEHOLDER_CAUSE_MAX_LINES: f32 = 3.0;

pub(super) const CLASS_ROOT: &str = "mesh-error-placeholder";
pub(super) const CLASS_BADGE: &str = "mesh-error-placeholder-badge";
pub(super) const CLASS_COPY: &str = "mesh-error-placeholder-copy";
pub(super) const CLASS_TITLE: &str = "mesh-error-placeholder-title";
pub(super) const CLASS_CAUSE: &str = "mesh-error-placeholder-cause";
pub(super) const CLASS_HINT: &str = "mesh-error-placeholder-hint";

const TITLE_KEY: &str = "error_placeholder.title";
const HINT_KEY: &str = "error_placeholder.hint";
const TITLE_FALLBACK: &str = "{name} ran into a problem";
const HINT_FALLBACK: &str = "Details in Settings → Diagnostics";

/// Core translations for the card. The shell loads them into the core locale
/// domain; without them the English fallbacks above apply.
pub fn error_placeholder_translations() -> Vec<mesh_core_locale::TranslationSet> {
    [
        ("en", TITLE_FALLBACK, HINT_FALLBACK),
        (
            "sk",
            "V module {name} nastala chyba",
            "Podrobnosti nájdete v Nastaveniach → Diagnostika",
        ),
    ]
    .into_iter()
    .map(|(locale, title, hint)| mesh_core_locale::TranslationSet {
        locale: locale.to_string(),
        messages: [
            (TITLE_KEY.to_string(), title.to_string()),
            (HINT_KEY.to_string(), hint.to_string()),
        ]
        .into_iter()
        .collect(),
    })
    .collect()
}

/// What the card says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ErrorPlaceholderContent {
    pub(super) title: String,
    pub(super) cause: String,
    pub(super) hint: String,
}

impl ErrorPlaceholderContent {
    pub(super) fn new(
        locale: &mesh_core_locale::LocaleSnapshot,
        module_id: &str,
        message: &str,
    ) -> Self {
        let translator = locale.core_translator();
        let args = [(
            "name".to_string(),
            mesh_core_diagnostics::readable_module_name(module_id),
        )]
        .into_iter()
        .collect();
        let title = translator
            .translate_with(TITLE_KEY, &args)
            .unwrap_or_else(|| TITLE_FALLBACK.replace("{name}", &args["name"]));
        let hint = translator
            .translate(HINT_KEY)
            .unwrap_or(HINT_FALLBACK)
            .to_string();
        Self {
            title,
            cause: mesh_core_diagnostics::summarize_issue_message(message),
            hint,
        }
    }
}

/// Inline declarations win over theme and host rules, so the card looks the
/// same under any theme; tokens carry fallbacks for a theme that omits them.
const ROOT_STYLE: &str = "flex-direction: row; align-items: flex-start; gap: 10px; \
    width: auto; height: auto; padding: 10px 12px; margin: 0; \
    border-width: 1px; border-style: solid; \
    border-color: var(--color-error, #e5484d); border-radius: 12px; \
    background: var(--color-surface-container-high, #26272b); opacity: 1;";
const BADGE_STYLE: &str = "width: 20px; height: 20px; padding: 0; margin: 0; \
    flex-direction: row; align-items: center; justify-content: center; \
    border-width: 0; border-radius: 10px; background: var(--color-error, #e5484d);";
const BADGE_TEXT_STYLE: &str = "width: auto; height: auto; font-size: 13px; \
    font-weight: 700; line-height: 1.2; color: var(--color-on-error, #ffffff); \
    background: transparent;";
const COPY_STYLE: &str = "flex-direction: column; gap: 2px; width: auto; height: auto; \
    padding: 0; margin: 0; border-width: 0; background: transparent;";
const TITLE_STYLE: &str = "width: auto; height: auto; font-size: 13px; font-weight: 600; \
    line-height: 1.35; color: var(--color-on-surface, #f2f2f3); background: transparent;";
const CAUSE_STYLE: &str = "width: auto; height: auto; font-size: 12px; font-weight: 400; \
    line-height: 1.34; color: var(--color-on-surface-variant, #c3c4c9); \
    background: transparent;";
const HINT_STYLE: &str = "width: auto; height: auto; font-size: 11px; font-weight: 500; \
    line-height: 1.4; color: var(--color-error, #e5484d); background: transparent;";

/// Build the bounded card. Every node carries the error-placeholder mark, so
/// the shell re-applies [`super::rendering`]'s size constraints after any
/// restyle and the card cannot take over its host's layout.
pub(super) fn error_placeholder_widget(content: &ErrorPlaceholderContent) -> WidgetNode {
    let mut root = placeholder_node("box", CLASS_ROOT, ROOT_STYLE);
    root.attributes.insert(Prop::Role, "alert".into());
    root.attributes.insert(
        Prop::AriaLabel,
        format!("{}. {}", content.title, content.cause),
    );

    let mut badge = placeholder_node("box", CLASS_BADGE, BADGE_STYLE);
    badge.attributes.insert(Prop::AriaHidden, "true".into());
    let mut mark = placeholder_node("text", "", BADGE_TEXT_STYLE);
    mark.attributes.insert(Prop::Content, "!".into());
    badge.children.push(mark);

    let mut copy = placeholder_node("box", CLASS_COPY, COPY_STYLE);
    for (class, style, text) in [
        (CLASS_TITLE, TITLE_STYLE, &content.title),
        (CLASS_CAUSE, CAUSE_STYLE, &content.cause),
        (CLASS_HINT, HINT_STYLE, &content.hint),
    ] {
        let mut node = placeholder_node("text", class, style);
        node.attributes.insert(Prop::Content, text.clone());
        copy.children.push(node);
    }

    root.children.push(badge);
    root.children.push(copy);
    root
}

fn placeholder_node(tag: &str, class: &str, style: &str) -> WidgetNode {
    let mut node = WidgetNode::new(tag);
    if !class.is_empty() {
        node.attributes.insert(Prop::Class, class.into());
    }
    node.attributes.insert(Prop::Style, style.into());
    node.mark_error_placeholder();
    node
}

/// The role a placeholder node plays, from its generated class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PlaceholderPart {
    Root,
    Badge,
    Copy,
    SingleLine,
    Cause,
    Other,
}

pub(super) fn placeholder_part(node: &WidgetNode) -> PlaceholderPart {
    match node.attributes.get(Prop::Class).map(String::as_str) {
        Some(CLASS_ROOT) => PlaceholderPart::Root,
        Some(CLASS_BADGE) => PlaceholderPart::Badge,
        Some(CLASS_COPY) => PlaceholderPart::Copy,
        Some(CLASS_TITLE | CLASS_HINT) => PlaceholderPart::SingleLine,
        Some(CLASS_CAUSE) => PlaceholderPart::Cause,
        _ => PlaceholderPart::Other,
    }
}

/// Cards of one surface that show only their title line.
#[derive(Debug, Default)]
pub(super) struct ErrorCards {
    /// Height each collapsed card may use, by card root.
    rooms: HashMap<NodeId, f32>,
    /// Root styles collapsing replaced. Kept after a card expands: a memoized
    /// component subtree can bring its collapsed node back in a later build.
    full_styles: HashMap<NodeId, (Edges, AlignItems)>,
}

impl ErrorCards {
    /// Show every card in full, so layout can tell what it needs. Returns the
    /// nodes whose style changed.
    pub(super) fn expand(&self, tree: &mut WidgetNode) -> HashSet<NodeId> {
        let mut changed = HashSet::new();
        for_each_card(tree, &mut |card| {
            if !is_collapsed(card) {
                return;
            }
            if let Some((padding, align_items)) = self.full_styles.get(&card.id) {
                card.computed_style.padding = *padding;
                card.computed_style.align_items = *align_items;
            }
            card.computed_style.max_height = Dimension::Px(ERROR_PLACEHOLDER_MAX_HEIGHT);
            for_each_detail(card, &mut |detail| detail.computed_style.display = Display::Flex);
            collect_ids(card, &mut changed);
        });
        changed
    }

    /// Collapse the cards the last [`Self::fit`] found short of room, after a
    /// restyle that keeps the layout. Returns the nodes whose style changed.
    pub(super) fn collapse(&mut self, tree: &mut WidgetNode) -> HashSet<NodeId> {
        let mut changed = HashSet::new();
        if self.rooms.is_empty() {
            return changed;
        }
        let Self { rooms, full_styles } = self;
        for_each_card(tree, &mut |card| {
            let Some(&room) = rooms.get(&card.id) else {
                return;
            };
            if is_collapsed(card) {
                return;
            }
            let style = &mut card.computed_style;
            full_styles.insert(card.id, (style.padding, style.align_items));
            let border = style.border_width.top + style.border_width.bottom;
            let spare = ((room - border - line_height(card)) / 2.0).max(0.0);
            let style = &mut card.computed_style;
            style.padding.top = style.padding.top.min(spare);
            style.padding.bottom = style.padding.bottom.min(spare);
            style.align_items = AlignItems::Center;
            style.max_height = Dimension::Px(room.min(ERROR_PLACEHOLDER_MAX_HEIGHT));
            for_each_detail(card, &mut |detail| detail.computed_style.display = Display::None);
            collect_ids(card, &mut changed);
        });
        changed
    }

    /// Find the cards that, laid out in full, are clipped or overflow a host.
    /// `surface_height` bounds the tree root; `None` while the surface takes
    /// its height from its content.
    pub(super) fn fit(&mut self, tree: &WidgetNode, surface_height: Option<f32>) {
        self.rooms.clear();
        let surface = surface_height.map_or(Span::UNBOUNDED, |height| Span {
            top: 0.0,
            bottom: height,
        });
        measure_rooms(tree, surface, &mut self.rooms);
    }
}

/// Vertical extent available to a node.
#[derive(Debug, Clone, Copy)]
struct Span {
    top: f32,
    bottom: f32,
}

impl Span {
    const UNBOUNDED: Self = Self {
        top: f32::NEG_INFINITY,
        bottom: f32::INFINITY,
    };

    fn clipped_to(self, node: &WidgetNode) -> Self {
        Self {
            top: self.top.max(node.layout.y),
            bottom: self.bottom.min(node.layout.y + node.layout.height),
        }
    }
}

fn measure_rooms(node: &WidgetNode, host: Span, rooms: &mut HashMap<NodeId, f32>) {
    // Promoted wrappers are zero-size placeholders of another surface, and an
    // out-of-flow box is not confined to its parent.
    if node.is_promoted_popover() || node.is_promoted_window() {
        for child in &node.children {
            measure_rooms(child, Span::UNBOUNDED, rooms);
        }
        return;
    }
    let host = match node.computed_style.position {
        Position::Absolute | Position::Fixed => Span::UNBOUNDED,
        Position::Static | Position::Relative => host,
    };
    if is_card(node) {
        let own = host.clipped_to(node);
        let room = (own.bottom - own.top).max(0.0);
        let content_bottom = node
            .children
            .iter()
            .map(|child| child.layout.y + child.layout.height)
            .fold(node.layout.y, f32::max);
        let style = &node.computed_style;
        let needed = content_bottom - node.layout.y + style.padding.bottom + style.border_width.bottom;
        if needed > room + 0.5 {
            rooms.insert(node.id, room);
        }
        return;
    }
    let inner = match node.computed_style.overflow_y {
        Overflow::Auto | Overflow::Scroll => Span::UNBOUNDED,
        Overflow::Visible | Overflow::Hidden => host.clipped_to(node),
    };
    for child in &node.children {
        measure_rooms(child, inner, rooms);
    }
}

fn is_card(node: &WidgetNode) -> bool {
    node.is_error_placeholder() && placeholder_part(node) == PlaceholderPart::Root
}

fn is_detail(node: &WidgetNode) -> bool {
    matches!(
        node.attributes.get(Prop::Class).map(String::as_str),
        Some(CLASS_CAUSE | CLASS_HINT)
    )
}

fn is_collapsed(card: &WidgetNode) -> bool {
    card.children
        .iter()
        .flat_map(|part| &part.children)
        .any(|node| is_detail(node) && node.computed_style.display == Display::None)
}

/// Height of the badge and title, the parts a collapsed card keeps.
fn line_height(card: &WidgetNode) -> f32 {
    card.children
        .iter()
        .flat_map(|part| match placeholder_part(part) {
            PlaceholderPart::Badge => std::slice::from_ref(part).iter(),
            _ => part.children.iter(),
        })
        .filter(|node| !is_detail(node))
        .map(|node| node.layout.height)
        .fold(0.0, f32::max)
}

fn contains_card(node: &WidgetNode) -> bool {
    is_card(node) || node.children.iter().any(contains_card)
}

/// Visits cards only through ancestors that hold one, so shared subtrees
/// without a card are not copied.
fn for_each_card(node: &mut WidgetNode, visit: &mut impl FnMut(&mut WidgetNode)) {
    if is_card(node) {
        visit(node);
        return;
    }
    let holders: Vec<usize> = node
        .children
        .iter()
        .enumerate()
        .filter(|(_, child)| contains_card(child))
        .map(|(index, _)| index)
        .collect();
    for index in holders {
        for_each_card(&mut node.children[index], visit);
    }
}

fn for_each_detail(card: &mut WidgetNode, visit: &mut impl FnMut(&mut WidgetNode)) {
    for part in &mut card.children {
        for node in &mut part.children {
            if is_detail(node) {
                visit(node);
            }
        }
    }
}

fn collect_ids(node: &WidgetNode, out: &mut HashSet<NodeId>) {
    out.insert(node.id);
    for child in &node.children {
        collect_ids(child, out);
    }
}
