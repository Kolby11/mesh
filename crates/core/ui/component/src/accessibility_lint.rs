use crate::{
    Attribute, AttributeValue, ComponentFile, ElementNode, Selector, SourceSpan, StyleValue,
    TemplateNode,
};
use std::collections::BTreeSet;

/// Every role name an element may carry, canonical and ARIA spellings alike.
/// Another name reaches assistive technology as an unnamed container.
pub const ACCESSIBILITY_ROLES: &[&str] = &[
    "alert",
    "alertdialog",
    "application",
    "article",
    "banner",
    "button",
    "cell",
    "checkbox",
    "columnheader",
    "combobox",
    "complementary",
    "contentinfo",
    "dialog",
    "document",
    "feed",
    "figure",
    "form",
    "generic",
    "grid",
    "gridcell",
    "group",
    "heading",
    "image",
    "img",
    "label",
    "link",
    "list",
    "list-item",
    "listbox",
    "listitem",
    "log",
    "main",
    "menu",
    "menu-item",
    "menubar",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "meter",
    "navigation",
    "none",
    "note",
    "option",
    "presentation",
    "progress-bar",
    "progressbar",
    "radio",
    "radio-group",
    "radiogroup",
    "region",
    "row",
    "rowheader",
    "search",
    "searchbox",
    "separator",
    "slider",
    "spinbutton",
    "status",
    "switch",
    "tab",
    "tab-list",
    "tab-panel",
    "table",
    "tablist",
    "tabpanel",
    "text-input",
    "textbox",
    "timer",
    "toolbar",
    "tooltip",
    "tree",
    "treeitem",
];

/// One accessibility defect that the source alone proves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessibilityLint {
    /// Stable rule name, shared with the check of the running tree.
    pub rule: &'static str,
    pub tag: String,
    /// The attribute or CSS property at fault, if there is one.
    pub attribute: Option<String>,
    /// What is wrong and how to fix it.
    pub message: String,
    pub span: SourceSpan,
}

/// Why a static accessibility attribute value is not valid, or `None` when it
/// is or the attribute has no fixed vocabulary.
pub fn invalid_accessibility_value(attribute: &str, value: &str) -> Option<String> {
    let value = value.trim();
    let one_of = |allowed: &[&str]| {
        (!allowed.contains(&value)).then(|| format!("use one of: {}", allowed.join(", ")))
    };
    match attribute {
        "role" | "aria-role" => (!value.is_empty()
            && !ACCESSIBILITY_ROLES.contains(&value.to_ascii_lowercase().as_str()))
        .then(|| "use a role from spec 09 §2".to_string()),
        "aria-hidden" | "aria-disabled" | "aria-expanded" | "aria-selected" | "aria-busy"
        | "aria-required" | "aria-modal" | "aria-readonly" | "aria-atomic" => {
            one_of(&["true", "false"])
        }
        "aria-checked" | "aria-pressed" => one_of(&["true", "false", "mixed"]),
        "aria-invalid" => one_of(&["true", "false", "grammar", "spelling"]),
        "aria-live" => one_of(&["off", "polite", "assertive"]),
        "aria-orientation" => one_of(&["horizontal", "vertical"]),
        "aria-haspopup" => one_of(&["true", "false", "menu", "listbox", "tree", "grid", "dialog"]),
        "aria-current" => one_of(&["true", "false", "page", "step", "location", "date", "time"]),
        "aria-level" => (!value
            .parse::<u8>()
            .is_ok_and(|level| (1..=6).contains(&level)))
        .then(|| "use an integer from 1 to 6".to_string()),
        "aria-setsize" | "aria-posinset" => (!value.parse::<u32>().is_ok_and(|count| count > 0))
            .then(|| "use a positive integer".to_string()),
        "tabindex" => value
            .parse::<i32>()
            .is_err()
            .then(|| "use an integer".to_string()),
        _ => None,
    }
}

/// Accessibility defects in one component's source. Only what the source
/// proves is reported: a dynamic value, a child component or a slot may supply
/// what looks missing, and the check of the running tree covers those.
pub fn component_accessibility_lints(component: &ComponentFile) -> Vec<AccessibilityLint> {
    let mut lints = Vec::new();
    let mut elements = Vec::new();
    if let Some(template) = &component.template {
        walk(&template.root, false, &mut lints, &mut elements);
    }
    hidden_focus(component, &elements, &mut lints);
    lints.sort_by_key(|lint| (lint.span.start, lint.rule));
    lints
}

fn walk<'a>(
    nodes: &'a [TemplateNode],
    hidden: bool,
    lints: &mut Vec<AccessibilityLint>,
    elements: &mut Vec<&'a ElementNode>,
) {
    for node in nodes {
        match node {
            TemplateNode::Element(element) => {
                elements.push(element);
                let hidden = hidden || static_value(element, "aria-hidden") == Some("true");
                check_element(element, hidden, lints);
                walk(&element.children, hidden, lints, elements);
            }
            TemplateNode::If(node) => {
                walk(&node.then_children, hidden, lints, elements);
                walk(&node.else_children, hidden, lints, elements);
            }
            TemplateNode::For(node) => walk(&node.children, hidden, lints, elements),
            TemplateNode::Component(node) => walk(&node.children, hidden, lints, elements),
            TemplateNode::Slot(_) | TemplateNode::Text(_) | TemplateNode::Expr(_) => {}
        }
    }
}

fn check_element(element: &ElementNode, hidden: bool, lints: &mut Vec<AccessibilityLint>) {
    let tag = element.tag.as_str();
    let mut report = |rule, attribute: Option<&str>, span, message| {
        lints.push(AccessibilityLint {
            rule,
            tag: tag.to_string(),
            attribute: attribute.map(str::to_string),
            message,
            span,
        });
    };

    for attribute in &element.attributes {
        if let AttributeValue::Static(value) = &attribute.value
            && let Some(fix) = invalid_accessibility_value(&attribute.name, value)
        {
            let rule = if attribute.name.ends_with("role") {
                "invalid_role"
            } else {
                "invalid_state_value"
            };
            report(
                rule,
                Some(&attribute.name),
                attribute.span.unwrap_or(element.span),
                format!(
                    "{}=\"{value}\" on <{tag}> is not valid; {fix}",
                    attribute.name
                ),
            );
        }
    }

    let role = static_value(element, "role").or_else(|| static_value(element, "aria-role"));
    let decorative = matches!(role, Some("none" | "presentation"));
    let focusable = is_natively_focusable(tag) || has(element, "tabindex");
    let reachable = match static_value(element, "tabindex") {
        Some(index) => !index.trim().starts_with('-'),
        None => focusable,
    };

    if hidden && reachable && static_value(element, "disabled") != Some("true") {
        report(
            "focusable_in_hidden",
            Some("aria-hidden"),
            element.span,
            format!(
                "<{tag}> can take the keyboard focus inside aria-hidden content; remove aria-hidden or set tabindex=\"-1\""
            ),
        );
        return;
    }
    if hidden {
        return;
    }

    if let Some(click) = element
        .attributes
        .iter()
        .find(|attribute| matches!(attribute.name.as_str(), "onclick" | "onactivate"))
        && !decorative
        // A dialog over a closing backdrop keeps clicks inside it from closing it.
        && !is_dialog(tag, role)
    {
        let span = click.span.unwrap_or(element.span);
        if !focusable {
            report(
                "click_without_keyboard",
                Some(&click.name),
                span,
                format!(
                    "{} on <{tag}> cannot be reached with the keyboard; use <button>, or add tabindex=\"0\" and a role, or role=\"presentation\" when another control does the same",
                    click.name
                ),
            );
        } else if role.is_none()
            && !has(element, "role")
            && !has(element, "aria-role")
            && !is_natively_focusable(tag)
        {
            report(
                "click_without_role",
                Some("role"),
                span,
                format!("<{tag}> can be activated but has no role; add role=\"button\""),
            );
        }
    }

    if needs_name(tag, role) && !decorative && !has_name(element) {
        report(
            "missing_name",
            Some("aria-label"),
            element.span,
            format!("<{tag}> has no accessible name; add text, aria-label or aria-labelledby"),
        );
    }
    if is_dialog(tag, role) && !has_authored_name(element) {
        report(
            "unlabelled_dialog",
            Some("aria-label"),
            element.span,
            format!("<{tag}> is announced without a name; add aria-label or aria-labelledby"),
        );
    }
}

/// A focus style that removes the platform's outline and puts nothing in its
/// place leaves the keyboard user without a pointer. Text inputs are exempt:
/// their caret shows the focus.
fn hidden_focus(
    component: &ComponentFile,
    elements: &[&ElementNode],
    lints: &mut Vec<AccessibilityLint>,
) {
    let Some(style) = &component.style else {
        return;
    };
    let shown: BTreeSet<&str> = style
        .rules
        .iter()
        .filter(|rule| {
            has_focus_state(&rule.selector)
                && rule.declarations.iter().any(|declaration| {
                    !declaration.property.starts_with("outline")
                        && !declaration.property.starts_with("transition")
                        || declaration.property.starts_with("outline")
                            && !removes_outline(&declaration.property, &declaration.value)
                })
        })
        .flat_map(|rule| subject_names(&rule.selector))
        .collect();
    for rule in &style.rules {
        if !rule
            .declarations
            .iter()
            .any(|declaration| removes_outline(&declaration.property, &declaration.value))
        {
            continue;
        }
        let names = subject_names(&rule.selector);
        if names.iter().any(|name| shown.contains(name)) {
            continue;
        }
        let mut targets = elements
            .iter()
            .filter(|element| names.iter().any(|name| is_named(element, name)))
            .peekable();
        if targets.peek().is_some() && targets.all(|element| is_text_input(&element.tag)) {
            continue;
        }
        lints.push(AccessibilityLint {
            rule: "hidden_focus",
            tag: names.first().copied().unwrap_or("*").to_string(),
            attribute: Some("outline".to_string()),
            message: format!(
                "{} removes the focus outline and nothing replaces it; keep the outline or style :focus-visible another way",
                rule.selector
            ),
            span: style.span,
        });
    }
}

fn removes_outline(property: &str, value: &StyleValue) -> bool {
    let StyleValue::Literal(value) = value else {
        return false;
    };
    matches!(property, "outline" | "outline-width" | "outline-style")
        && matches!(value.trim(), "none" | "0" | "0px")
}

fn has_focus_state(selector: &Selector) -> bool {
    match selector {
        Selector::State(host, state) => state.starts_with("focus") || host.contains(":focus"),
        Selector::Compound(parts) => parts.iter().any(has_focus_state),
        Selector::PseudoElement(host, _) => has_focus_state(host),
        Selector::Complex(ancestor, _, subject) => {
            has_focus_state(ancestor) || has_focus_state(subject)
        }
        _ => false,
    }
}

/// The tags, classes and ids that name a selector's subject.
fn subject_names(selector: &Selector) -> Vec<&str> {
    match selector {
        Selector::Tag(name) | Selector::Class(name) | Selector::Id(name) => vec![name],
        Selector::State(host, _) => {
            let host = host.trim_start_matches(['.', '#']);
            if host.is_empty() {
                Vec::new()
            } else {
                vec![host]
            }
        }
        Selector::Compound(parts) => parts.iter().flat_map(subject_names).collect(),
        Selector::PseudoElement(host, _) => subject_names(host),
        Selector::Complex(_, _, subject) => subject_names(subject),
        Selector::Universal | Selector::Module(_) => Vec::new(),
    }
}

fn is_named(element: &ElementNode, name: &str) -> bool {
    element.tag == name
        || static_value(element, "id") == Some(name)
        || static_value(element, "class")
            .is_some_and(|classes| classes.split_whitespace().any(|class| class == name))
}

fn attribute<'a>(element: &'a ElementNode, name: &str) -> Option<&'a Attribute> {
    element
        .attributes
        .iter()
        .find(|attribute| attribute.name == name)
}

fn has(element: &ElementNode, name: &str) -> bool {
    attribute(element, name).is_some()
}

fn static_value<'a>(element: &'a ElementNode, name: &str) -> Option<&'a str> {
    match &attribute(element, name)?.value {
        AttributeValue::Static(value) => Some(value),
        _ => None,
    }
}

/// Whether the attribute is present and not known to be empty.
fn supplies(element: &ElementNode, name: &str) -> bool {
    has(element, name) && static_value(element, name).is_none_or(|value| !value.trim().is_empty())
}

fn has_authored_name(element: &ElementNode) -> bool {
    ["aria-label", "label", "aria-labelledby", "alt", "title"]
        .into_iter()
        .any(|name| supplies(element, name))
}

fn has_name(element: &ElementNode) -> bool {
    has_authored_name(element)
        || (is_text_input(&element.tag) && supplies(element, "placeholder"))
        || (!is_value_control(&element.tag) && element.children.iter().any(may_render_text))
}

fn may_render_text(node: &TemplateNode) -> bool {
    match node {
        TemplateNode::Text(text) => !text.content.trim().is_empty(),
        TemplateNode::Expr(_) | TemplateNode::Component(_) | TemplateNode::Slot(_) => true,
        TemplateNode::If(node) => node
            .then_children
            .iter()
            .chain(&node.else_children)
            .any(may_render_text),
        TemplateNode::For(node) => node.children.iter().any(may_render_text),
        TemplateNode::Element(element) => {
            static_value(element, "aria-hidden") != Some("true")
                && (has_authored_name(element)
                    || ["content", "text", "value"]
                        .into_iter()
                        .any(|name| supplies(element, name))
                    || element.children.iter().any(may_render_text))
        }
    }
}

fn needs_name(tag: &str, role: Option<&str>) -> bool {
    match role {
        Some(role) => matches!(
            role,
            "button"
                | "link"
                | "slider"
                | "checkbox"
                | "switch"
                | "menuitem"
                | "menu-item"
                | "menuitemradio"
                | "menuitemcheckbox"
                | "tab"
                | "combobox"
                | "option"
                | "radio"
                | "textbox"
                | "searchbox"
        ),
        None => {
            is_text_input(tag)
                || is_value_control(tag)
                || matches!(
                    tag,
                    "button"
                        | "icon-button"
                        | "toggle-button"
                        | "command-button"
                        | "link-button"
                        | "option"
                        | "menu-item"
                        | "command-item"
                        | "preference-row"
                        | "tab"
                )
        }
    }
}

fn is_dialog(tag: &str, role: Option<&str>) -> bool {
    match role {
        Some(role) => matches!(role, "dialog" | "alertdialog"),
        // A popover takes its trigger's name, which only the running tree knows.
        None => matches!(tag, "dialog" | "sheet"),
    }
}

fn is_text_input(tag: &str) -> bool {
    matches!(
        tag,
        "input"
            | "textarea"
            | "search"
            | "password"
            | "number-input"
            | "stepper"
            | "text-input"
            | "password-input"
            | "search-input"
            | "email-input"
            | "url-input"
    )
}

/// Controls whose content is a value, not a name.
fn is_value_control(tag: &str) -> bool {
    matches!(tag, "slider" | "select" | "switch" | "checkbox" | "radio")
}

fn is_natively_focusable(tag: &str) -> bool {
    is_text_input(tag)
        || is_value_control(tag)
        || matches!(
            tag,
            "button"
                | "icon-button"
                | "toggle-button"
                | "command-button"
                | "link-button"
                | "option"
                | "segmented-control"
                | "menu"
                | "menu-item"
                | "command-item"
                | "preference-row"
                | "tabs"
                | "tab"
                | "accordion"
                | "details"
                | "list"
                | "list-item"
                | "table"
                | "tree"
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_component;

    fn rules(template: &str, style: &str) -> Vec<&'static str> {
        let source = format!("<template>\n{template}\n</template>\n<style>\n{style}\n</style>\n");
        component_accessibility_lints(&parse_component(&source).unwrap())
            .into_iter()
            .map(|lint| lint.rule)
            .collect()
    }

    #[test]
    fn an_icon_only_control_needs_a_name() {
        assert_eq!(
            rules(r#"<button><icon name="close"/></button>"#, ""),
            ["missing_name"]
        );
        for named in [
            r#"<button aria-label="Close"><icon name="close"/></button>"#,
            r#"<button title={hint}><icon name="close"/></button>"#,
            r#"<button><icon name="close"/><text>{label}</text></button>"#,
            r#"<button>Close</button>"#,
            r#"<input placeholder="Search"/>"#,
        ] {
            assert!(rules(named, "").is_empty(), "{named}");
        }
        assert_eq!(rules(r#"<slider min="0" max="1"/>"#, ""), ["missing_name"]);
    }

    #[test]
    fn a_click_needs_a_keyboard_path_and_a_role() {
        assert_eq!(
            rules(r#"<box onclick={open}></box>"#, ""),
            ["click_without_keyboard"]
        );
        assert_eq!(
            rules(r#"<box tabindex="0" onclick={open}></box>"#, ""),
            ["click_without_role"]
        );
        assert!(
            rules(
                r#"<box role="button" tabindex="0" aria-label="Open" onclick={open}></box>"#,
                ""
            )
            .is_empty()
        );
        assert!(rules(r#"<box role="presentation" onclick={close}></box>"#, "").is_empty());
        assert!(
            rules(
                r#"<box role="dialog" aria-label="Turn off" onclick={keep}></box>"#,
                ""
            )
            .is_empty()
        );
    }

    #[test]
    fn fixed_values_are_checked_and_dynamic_ones_are_not() {
        assert_eq!(rules(r#"<box role="buton"></box>"#, ""), ["invalid_role"]);
        assert_eq!(
            rules(r#"<text role="heading" aria-level="9">Title</text>"#, ""),
            ["invalid_state_value"]
        );
        assert!(rules(r#"<box role={role} aria-busy={busy}></box>"#, "").is_empty());
    }

    #[test]
    fn dialogs_need_a_name_and_hidden_content_no_focus() {
        assert_eq!(
            rules(r#"<column role="dialog"><text>Sure?</text></column>"#, ""),
            ["unlabelled_dialog"]
        );
        assert_eq!(
            rules(r#"<row aria-hidden="true"><button>Go</button></row>"#, ""),
            ["focusable_in_hidden"]
        );
        assert!(
            rules(
                r#"<row aria-hidden="true"><button tabindex="-1">Go</button></row>"#,
                ""
            )
            .is_empty()
        );
    }

    #[test]
    fn a_removed_focus_outline_needs_a_replacement() {
        let button = r#"<button class="chip">Go</button>"#;
        assert_eq!(
            rules(button, ".chip:focus-visible { outline: none; }"),
            ["hidden_focus"]
        );
        assert!(
            rules(
                button,
                ".chip { outline: none; } .chip:focus-visible { background: red; }"
            )
            .is_empty()
        );
        assert!(
            rules(
                r#"<input class="query" placeholder="Search"/>"#,
                ".query { outline: none; }"
            )
            .is_empty()
        );
    }
}
