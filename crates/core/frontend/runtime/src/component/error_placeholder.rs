//! The card a component is replaced with when it fails.
//!
//! It names the component in human terms, gives the one line that says what
//! broke and points at Settings → Diagnostics, where the `mesh.diagnostics`
//! service lists the full record. The technical message stays in the
//! diagnostic record and the log; the card never shows instance keys or
//! containment policy.
//!
//! A host shorter than the full card, such as a bar slot, gets a one-line
//! variant: the badge and the title, with the cause as its tooltip and in its
//! accessible name.

use mesh_core_elements::{Prop, WidgetNode};

/// Widest the card may grow; it shrinks with its host below this.
pub(super) const ERROR_PLACEHOLDER_MAX_WIDTH: f32 = 420.0;
/// Tallest the card may grow, enough for a title, three cause lines and a hint.
pub(super) const ERROR_PLACEHOLDER_MAX_HEIGHT: f32 = 132.0;
/// One line of cause text (12px at a 1.34 line height, rounded up); the cause
/// is clipped to three lines.
pub(super) const ERROR_PLACEHOLDER_CAUSE_LINE_HEIGHT: f32 = 16.5;
pub(super) const ERROR_PLACEHOLDER_CAUSE_MAX_LINES: f32 = 3.0;

/// Height of the full card with a one-line cause. A host that leaves less
/// gets the one-line variant.
pub(super) const ERROR_PLACEHOLDER_COMPACT_BELOW: f32 = 76.0;
/// Tallest the one-line variant may grow: its badge, padding and border.
pub(super) const ERROR_PLACEHOLDER_COMPACT_MAX_HEIGHT: f32 = 26.0;

pub(super) const CLASS_ROOT_COMPACT: &str = "mesh-error-placeholder mesh-error-placeholder-compact";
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

const COMPACT_ROOT_STYLE: &str = "flex-direction: row; align-items: center; gap: 6px; \
    width: auto; height: auto; padding: 2px 8px 2px 2px; margin: 0; \
    border-width: 1px; border-style: solid; \
    border-color: var(--color-error, #e5484d); border-radius: 13px; \
    background: var(--color-surface-container-high, #26272b); opacity: 1;";

/// Build the bounded card. Every node carries the error-placeholder mark, so
/// the shell re-applies [`super::rendering`]'s size constraints after any
/// restyle and the card cannot take over its host's layout.
/// `available_height` is the height the host leaves the card; zero means
/// unknown and builds the full card.
pub(super) fn error_placeholder_widget(
    content: &ErrorPlaceholderContent,
    available_height: f32,
) -> WidgetNode {
    let compact = available_height > 0.0 && available_height < ERROR_PLACEHOLDER_COMPACT_BELOW;
    let mut root = if compact {
        placeholder_node("box", CLASS_ROOT_COMPACT, COMPACT_ROOT_STYLE)
    } else {
        placeholder_node("box", CLASS_ROOT, ROOT_STYLE)
    };
    root.attributes.insert(Prop::Role, "alert".into());
    root.attributes.insert(
        Prop::AriaLabel,
        format!("{}. {}", content.title, content.cause),
    );
    if compact {
        root.attributes
            .insert(Prop::Title, format!("{} {}", content.cause, content.hint));
        let mut badge = placeholder_node("box", CLASS_BADGE, BADGE_STYLE);
        badge.attributes.insert(Prop::AriaHidden, "true".into());
        let mut mark = placeholder_node("text", "", BADGE_TEXT_STYLE);
        mark.attributes.insert(Prop::Content, "!".into());
        badge.children.push(mark);
        let mut title = placeholder_node("text", CLASS_TITLE, TITLE_STYLE);
        title.attributes.insert(Prop::Content, content.title.clone());
        root.children.push(badge);
        root.children.push(title);
        return root;
    }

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
    CompactRoot,
    Badge,
    Copy,
    SingleLine,
    Cause,
    Other,
}

pub(super) fn placeholder_part(node: &WidgetNode) -> PlaceholderPart {
    match node.attributes.get(Prop::Class).map(String::as_str) {
        Some(CLASS_ROOT) => PlaceholderPart::Root,
        Some(CLASS_ROOT_COMPACT) => PlaceholderPart::CompactRoot,
        Some(CLASS_BADGE) => PlaceholderPart::Badge,
        Some(CLASS_COPY) => PlaceholderPart::Copy,
        Some(CLASS_TITLE | CLASS_HINT) => PlaceholderPart::SingleLine,
        Some(CLASS_CAUSE) => PlaceholderPart::Cause,
        _ => PlaceholderPart::Other,
    }
}
