//! Accessibility check of a finished widget tree.
//!
//! The source lint in `mesh-core-component` reports what one file proves. This
//! check sees the composed, styled and laid-out tree, so it also covers names
//! and roles that arrive through props, nesting across components, contrast
//! and what the keyboard reaches. It walks the whole tree and is meant for the
//! test harness and `mesh-shell doctor --accessibility`, never for a frame.

use crate::{
    child_world_transform, collect_focus_traversal, node_has_layout_geometry, node_is_source,
    node_world_transform, push_node_clip, source_element_tag,
};
use mesh_core_elements::style::{BackgroundPaint, Color, ComputedStyle};
use mesh_core_elements::{
    AccessibilityInfo, AccessibilityRole, AccessibilityTree, AccessibilityTreeNode,
    AffineClipStack, AffineTransform, LayoutRect, NodeId, Prop, WidgetNode,
    invalid_accessibility_value, node_layout_bounds, root_transform,
};
use std::collections::{HashMap, HashSet};

/// Contrast WCAG 2.1 AA asks of body text.
const TEXT_CONTRAST: f64 = 4.5;
/// Contrast WCAG 2.1 AA asks of large text.
const LARGE_TEXT_CONTRAST: f64 = 3.0;
/// The side of the square WCAG 2.2 AA asks of a pointer target.
const TARGET_SIZE: f32 = 24.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AccessibilitySeverity {
    /// Someone cannot use or understand the element.
    Error,
    /// The element works but is harder to use than it should be.
    Hint,
}

/// One accessibility defect of a widget tree.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct AccessibilityFinding {
    /// Stable rule name.
    pub rule: &'static str,
    pub severity: AccessibilitySeverity,
    /// The element's retained key.
    pub key: String,
    pub tag: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribute: Option<String>,
    /// The element's accessible name, or its class when it has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub element: Option<String>,
    /// What is wrong and how to fix it.
    pub message: String,
}

impl AccessibilityFinding {
    pub fn new(
        rule: &'static str,
        severity: AccessibilitySeverity,
        node: &WidgetNode,
        attribute: Option<&str>,
        message: String,
    ) -> Self {
        Self {
            rule,
            severity,
            key: node.mesh_key().unwrap_or_default().to_string(),
            tag: source_element_tag(node).to_string(),
            attribute: attribute.map(str::to_string),
            element: node
                .accessibility
                .label
                .clone()
                .or_else(|| node.attributes.get(Prop::Class).cloned()),
            message,
        }
    }
}

/// Every defect in `root`, a normalized and laid-out tree or the subtree of a
/// promoted popover.
pub fn audit_accessibility(root: &WidgetNode) -> Vec<AccessibilityFinding> {
    let tree = AccessibilityTree::from_widget_tree(root);
    let semantics: HashMap<NodeId, &AccessibilityTreeNode> =
        tree.nodes.iter().map(|node| (node.id, node)).collect();
    let reachable: HashSet<String> = collect_focus_traversal(root).into_iter().collect();
    let modal = crate::active_modal_scope(root);
    let mut audit = Audit {
        semantics,
        reachable,
        findings: Vec::new(),
        painted: Vec::new(),
        targets: Vec::new(),
    };
    audit.visit(
        root,
        &Context {
            ancestors: Vec::new(),
            transform: root_transform(0.0, 0.0),
            clips: AffineClipStack::default(),
            opacity: 1.0,
            in_scope: modal.is_none(),
            modal,
        },
    );
    audit.target_sizes();
    audit.findings
}

#[derive(Clone)]
struct Context<'a> {
    ancestors: Vec<&'a WidgetNode>,
    transform: AffineTransform,
    clips: AffineClipStack,
    opacity: f64,
    /// Whether the keyboard may be here at all: an open modal keeps it out of
    /// everything else.
    in_scope: bool,
    modal: Option<&'a WidgetNode>,
}

/// What an element paints over the pixels beneath it.
enum Paint {
    Fill(Vec<[f64; 4]>),
    /// An image or anything else whose pixels the tree does not know.
    Unknown,
}

struct Audit<'a> {
    semantics: HashMap<NodeId, &'a AccessibilityTreeNode>,
    reachable: HashSet<String>,
    findings: Vec<AccessibilityFinding>,
    /// Painted boxes so far, in paint order.
    painted: Vec<(LayoutRect, Paint)>,
    targets: Vec<(&'a WidgetNode, LayoutRect)>,
}

impl<'a> Audit<'a> {
    fn visit(&mut self, node: &'a WidgetNode, context: &Context<'a>) {
        let mut context = context.clone();
        context.in_scope |= context.modal.is_some_and(|scope| std::ptr::eq(scope, node));
        let world = node_world_transform(context.transform, node);
        let bounds = node_layout_bounds(node, world);
        let style = &node.computed_style;
        context.opacity *= f64::from(style.opacity.clamp(0.0, 1.0));
        let laid_out = node_has_layout_geometry(node);
        let semantic = self.semantics.get(&node.id).copied();

        // A closed popover is not shown, and a promoted one is checked as its
        // own surface.
        if semantic.is_none() && !context.ancestors.is_empty() && node_is_source(node, &["popover"])
        {
            return;
        }

        if laid_out && context.opacity > 0.01 {
            self.paint(node, bounds, context.opacity);
        }
        match semantic {
            Some(semantic) => self.check(node, &semantic.info, bounds, laid_out, &context),
            None => self.check_hidden(node),
        }

        context.clips = push_node_clip(&context.clips, node, world);
        context.transform = child_world_transform(world, node);
        context.ancestors.push(node);
        for child in mesh_core_elements::children_in_paint_order(node) {
            self.visit(child, &context);
        }
    }

    fn report(
        &mut self,
        rule: &'static str,
        severity: AccessibilitySeverity,
        node: &WidgetNode,
        attribute: Option<&str>,
        message: String,
    ) {
        self.findings.push(AccessibilityFinding::new(
            rule, severity, node, attribute, message,
        ));
    }

    /// A node the semantic tree leaves out must not take the keyboard.
    fn check_hidden(&mut self, node: &WidgetNode) {
        if node
            .mesh_key()
            .is_some_and(|key| self.reachable.contains(key))
        {
            self.report(
                "focusable_in_hidden",
                AccessibilitySeverity::Error,
                node,
                Some("aria-hidden"),
                format!(
                    "<{}> can take the keyboard focus but is hidden from assistive technology; remove aria-hidden or set tabindex=\"-1\"",
                    source_element_tag(node)
                ),
            );
        }
    }

    fn check(
        &mut self,
        node: &'a WidgetNode,
        info: &AccessibilityInfo,
        bounds: LayoutRect,
        laid_out: bool,
        context: &Context<'a>,
    ) {
        use AccessibilitySeverity::Error;
        let tag = source_element_tag(node);
        for (name, value) in node.attributes.iter() {
            let name = name.as_str();
            if !value.trim().is_empty()
                && let Some(fix) = invalid_accessibility_value(name, value)
            {
                let rule = if name.ends_with("role") {
                    "invalid_role"
                } else {
                    "invalid_state_value"
                };
                self.report(
                    rule,
                    Error,
                    node,
                    Some(name),
                    format!("{name}=\"{value}\" on <{tag}> is not valid; {fix}"),
                );
            }
        }

        let disabled = info.state.disabled;
        let control = info.role.is_control()
            || matches!(&info.role, AccessibilityRole::Custom(role) if role.starts_with("menuitem"));
        if control && info.label.is_none() {
            self.report(
                "missing_name",
                Error,
                node,
                Some("aria-label"),
                format!(
                    "<{tag}> ({}) has no accessible name; add text, aria-label or aria-labelledby",
                    info.role.as_str()
                ),
            );
        }
        if info.role == AccessibilityRole::Dialog && info.label.is_none() {
            self.report(
                "unlabelled_dialog",
                Error,
                node,
                Some("aria-label"),
                format!("<{tag}> is announced without a name; add aria-label or aria-labelledby"),
            );
        }
        self.check_nesting(node, info, control, context);

        let visible = laid_out
            && !context
                .clips
                .bounds()
                .is_some_and(|clip| intersection(clip, bounds).is_none());
        if (control || info.activatable) && !disabled && visible && context.in_scope {
            self.check_reachable(node, info, control, context);
            self.targets.push((node, bounds));
        }
        if visible && !disabled && !context.ancestors.iter().any(|node| is_disabled(node)) {
            self.check_contrast(node, bounds, context.opacity);
        }
    }

    fn check_nesting(
        &mut self,
        node: &WidgetNode,
        info: &AccessibilityInfo,
        control: bool,
        context: &Context<'a>,
    ) {
        let roles: Vec<&AccessibilityRole> = context
            .ancestors
            .iter()
            .rev()
            .filter_map(|ancestor| self.semantics.get(&ancestor.id))
            .map(|semantic| &semantic.info.role)
            .collect();
        let custom = |role: &AccessibilityRole, names: &[&str]| matches!(role, AccessibilityRole::Custom(name) if names.contains(&name.as_str()));
        let owner = match &info.role {
            AccessibilityRole::Tab => {
                Some(("tablist", roles.contains(&&AccessibilityRole::TabList)))
            }
            AccessibilityRole::MenuItem => {
                Some(("menu", roles.contains(&&AccessibilityRole::Menu)))
            }
            AccessibilityRole::Option => {
                Some(("listbox", roles.contains(&&AccessibilityRole::ListBox)))
            }
            AccessibilityRole::Radio => Some((
                "radiogroup",
                roles.contains(&&AccessibilityRole::RadioGroup),
            )),
            AccessibilityRole::ListItem => Some((
                "list",
                roles.iter().any(|role| {
                    matches!(role, AccessibilityRole::List | AccessibilityRole::ListBox)
                }),
            )),
            role if custom(role, &["menuitemradio", "menuitemcheckbox"]) => {
                Some(("menu", roles.contains(&&AccessibilityRole::Menu)))
            }
            role if custom(role, &["row", "gridcell", "cell"]) => Some((
                "grid or table",
                roles.iter().any(|role| custom(role, &["grid", "table"])),
            )),
            role if custom(role, &["treeitem"]) => {
                Some(("tree", roles.iter().any(|role| custom(role, &["tree"]))))
            }
            _ => None,
        };
        // A mounted module's root is owned by whatever embeds it.
        if let Some((owner, false)) = owner
            && !roles.is_empty()
        {
            self.report(
                "role_without_owner",
                AccessibilitySeverity::Error,
                node,
                Some("role"),
                format!(
                    "{} needs an ancestor with role {owner}; set that role on the container",
                    info.role.as_str()
                ),
            );
        }
        if control
            && let Some(outer) = roles.iter().find(|role| {
                matches!(
                    role,
                    AccessibilityRole::Button
                        | AccessibilityRole::MenuItem
                        | AccessibilityRole::Option
                        | AccessibilityRole::Switch
                        | AccessibilityRole::Checkbox
                        | AccessibilityRole::Radio
                ) || custom(role, &["link"])
            })
        {
            self.report(
                "nested_control",
                AccessibilitySeverity::Error,
                node,
                Some("role"),
                format!(
                    "{} sits inside a {}; assistive technology presents only the outer one. Make them siblings or give the outer one a container role",
                    info.role.as_str(),
                    outer.as_str()
                ),
            );
        }
    }

    fn check_reachable(
        &mut self,
        node: &WidgetNode,
        info: &AccessibilityInfo,
        control: bool,
        context: &Context<'a>,
    ) {
        let reachable = node
            .mesh_key()
            .is_some_and(|key| self.reachable.contains(key));
        // `tabindex="-1"` says that another control or key does the same.
        let opted_out = node
            .attributes
            .get(Prop::Tabindex)
            .is_some_and(|value| value.trim() == "-1");
        if opted_out {
            return;
        }
        if !reachable && !self.roves(node, info, context) {
            self.report(
                "not_keyboard_reachable",
                AccessibilitySeverity::Error,
                node,
                Some("tabindex"),
                format!(
                    "<{}> can be clicked but Tab and the arrow keys do not reach it; use <button>, or add tabindex=\"0\"",
                    source_element_tag(node)
                ),
            );
        } else if !control && reachable && !has_activatable_role(&info.role) {
            self.report(
                "click_without_role",
                AccessibilitySeverity::Error,
                node,
                Some("role"),
                format!(
                    "<{}> can be activated but its role is {}; add role=\"button\"",
                    source_element_tag(node),
                    info.role.as_str()
                ),
            );
        }
    }

    /// Whether the node is an item of a composite the keyboard enters as one
    /// stop: the arrow keys take over from there.
    fn roves(&self, node: &WidgetNode, info: &AccessibilityInfo, context: &Context<'a>) -> bool {
        if node_is_source(node, &["tab", "option", "radio"])
            || info.role == AccessibilityRole::Option
        {
            return true;
        }
        context.ancestors.iter().rev().any(|ancestor| {
            let composite = self.semantics.get(&ancestor.id).is_some_and(|semantic| {
                matches!(
                    &semantic.info.role,
                    AccessibilityRole::Menu
                        | AccessibilityRole::Toolbar
                        | AccessibilityRole::TabList
                        | AccessibilityRole::RadioGroup
                        | AccessibilityRole::ListBox
                        | AccessibilityRole::List
                ) || matches!(&semantic.info.role, AccessibilityRole::Custom(role) if matches!(role.as_str(), "grid" | "tree"))
            });
            composite && self.has_stop(ancestor)
        })
    }

    fn has_stop(&self, node: &WidgetNode) -> bool {
        node.mesh_key()
            .is_some_and(|key| self.reachable.contains(key))
            || node.children.iter().any(|child| self.has_stop(child))
    }

    fn paint(&mut self, node: &WidgetNode, bounds: LayoutRect, opacity: f64) {
        // A shape's background fills its path, not its box.
        if matches!(node.tag.as_str(), "image" | "shape") {
            self.painted.push((bounds, Paint::Unknown));
            return;
        }
        let style = &node.computed_style;
        if style.background_color.a > 0 {
            self.painted.push((
                bounds,
                Paint::Fill(vec![rgba(style.background_color, opacity)]),
            ));
        }
        match &style.background_paint {
            BackgroundPaint::None => {}
            BackgroundPaint::Image(_) => self.painted.push((bounds, Paint::Unknown)),
            gradient => self.painted.push((
                bounds,
                Paint::Fill(
                    gradient
                        .stop_colors()
                        .into_iter()
                        .map(|color| rgba(color, opacity))
                        .collect(),
                ),
            )),
        }
    }

    /// Text that is too faint on every backdrop it can have. What lies under
    /// a translucent surface is unknown, so the text is measured over black
    /// and over white and reported only when it fails both.
    fn check_contrast(&mut self, node: &WidgetNode, bounds: LayoutRect, opacity: f64) {
        if node.tag != "text"
            || node
                .attributes
                .get(Prop::Content)
                .is_none_or(|text| !text.chars().any(char::is_alphanumeric))
        {
            return;
        }
        let style = &node.computed_style;
        let ink = rgba(style.color, opacity);
        // Invisible text is revealed by a state this frame is not in.
        if ink[3] < 0.05 {
            return;
        }
        let mut backdrops = vec![[0.0; 3], [1.0; 3]];
        for (area, paint) in &self.painted {
            let Some(shared) = intersection(*area, bounds) else {
                continue;
            };
            let covers = shared.width >= bounds.width - 1.0 && shared.height >= bounds.height - 1.0;
            match paint {
                Paint::Unknown => return,
                Paint::Fill(colors) if covers => {
                    backdrops = backdrops
                        .iter()
                        .flat_map(|backdrop| colors.iter().map(|color| over(*color, *backdrop)))
                        .collect();
                    if backdrops.len() > 64 {
                        return;
                    }
                }
                Paint::Fill(colors) if colors.iter().any(|color| color[3] > 0.05) => return,
                Paint::Fill(_) => {}
            }
        }
        let Some((best, backdrop)) = backdrops
            .iter()
            .map(|backdrop| (contrast_ratio(over(ink, *backdrop), *backdrop), *backdrop))
            .max_by(|(left, _), (right, _)| left.total_cmp(right))
        else {
            return;
        };
        let large =
            style.font_size >= 24.0 || (style.font_size >= 18.5 && style.font_weight >= 700);
        let needed = if large {
            LARGE_TEXT_CONTRAST
        } else {
            TEXT_CONTRAST
        };
        if best < needed {
            self.report(
                "low_contrast",
                AccessibilitySeverity::Error,
                node,
                Some("color"),
                format!(
                    "text contrast is {best:.2}:1 ({} on {}) and needs {needed}:1; use a stronger text token",
                    hex(over(ink, backdrop)),
                    hex(backdrop)
                ),
            );
        }
    }

    /// Targets under 24 px that also have another target within the 24 px
    /// circle around their centre (WCAG 2.5.8 with its spacing exception).
    fn target_sizes(&mut self) {
        let targets = std::mem::take(&mut self.targets);
        for (index, (node, bounds)) in targets.iter().enumerate() {
            if bounds.width >= TARGET_SIZE - 0.5 && bounds.height >= TARGET_SIZE - 0.5 {
                continue;
            }
            let (x, y) = (
                bounds.x + bounds.width / 2.0,
                bounds.y + bounds.height / 2.0,
            );
            let crowded = targets.iter().enumerate().any(|(other, (_, area))| {
                let dx = (area.x - x).max(x - area.x - area.width).max(0.0);
                let dy = (area.y - y).max(y - area.y - area.height).max(0.0);
                other != index && dx.hypot(dy) < TARGET_SIZE / 2.0
            });
            if crowded {
                self.report(
                    "small_target",
                    AccessibilitySeverity::Hint,
                    node,
                    None,
                    format!(
                        "the target is {:.0}×{:.0} px with another one beside it; make it at least 24×24 px or space them apart",
                        bounds.width, bounds.height
                    ),
                );
            }
        }
    }
}

/// Whether giving `key` the focus shows on screen: on the element, on one of
/// its parts, or on what it shares a parent or grandparent with, where a
/// component draws the ring for an invisible native control. `rest` is the
/// tree before and `focused` the tree after; `previous` lost the focus.
pub fn focus_is_visible(
    rest: &WidgetNode,
    focused: &WidgetNode,
    key: &str,
    previous: Option<&str>,
) -> bool {
    let (Some(before), Some(after)) = (path_to(rest, key), path_to(focused, key)) else {
        return true;
    };
    if before
        .last()
        .zip(after.last())
        .is_some_and(|(rest, focused)| shows_focus(rest, focused))
    {
        return true;
    }
    let around = |path: &[&WidgetNode]| path.len().saturating_sub(3);
    changed_around(before[around(&before)], after[around(&after)], previous)
}

fn path_to<'a>(node: &'a WidgetNode, key: &str) -> Option<Vec<&'a WidgetNode>> {
    if node.mesh_key() == Some(key) {
        return Some(vec![node]);
    }
    node.children.iter().find_map(|child| {
        let mut path = path_to(child, key)?;
        path.insert(0, node);
        Some(path)
    })
}

/// Whether anything but the element that lost the focus paints differently.
fn changed_around(rest: &WidgetNode, focused: &WidgetNode, previous: Option<&str>) -> bool {
    if previous.is_some() && focused.mesh_key() == previous {
        return false;
    }
    paint_differs(&rest.computed_style, &focused.computed_style)
        || rest
            .children
            .iter()
            .zip(&focused.children)
            .any(|(rest, focused)| changed_around(rest, focused, previous))
}

/// Whether `focused` looks different from the same element at `rest`. A text
/// input shows its caret; the parts of a native control are its children.
fn shows_focus(rest: &WidgetNode, focused: &WidgetNode) -> bool {
    if focused.tag == "input" {
        return true;
    }
    let outline = focused.computed_style.outline;
    if outline.width > 0.0 && outline.color.a > 0 {
        return true;
    }
    paint_differs(&rest.computed_style, &focused.computed_style)
        || rest
            .children
            .iter()
            .zip(&focused.children)
            .any(|(rest, focused)| shows_focus(rest, focused))
}

fn paint_differs(before: &ComputedStyle, after: &ComputedStyle) -> bool {
    before.background_color != after.background_color
        || before.background_paint != after.background_paint
        || before.border_color != after.border_color
        || before.border_width != after.border_width
        || before.box_shadow != after.box_shadow
        || before.color != after.color
        || before.opacity != after.opacity
        || before.transform != after.transform
        || before.outline != after.outline
}

fn hex(color: [f64; 3]) -> String {
    let [red, green, blue] = color.map(|channel| (channel * 255.0).round() as u8);
    format!("#{red:02x}{green:02x}{blue:02x}")
}

fn has_activatable_role(role: &AccessibilityRole) -> bool {
    role.is_control()
        || matches!(role, AccessibilityRole::ListItem)
        || matches!(role, AccessibilityRole::Custom(name) if matches!(
            name.as_str(),
            "menuitemradio" | "menuitemcheckbox" | "gridcell" | "treeitem" | "spinbutton"
        ))
}

fn is_disabled(node: &WidgetNode) -> bool {
    node.accessibility.state.disabled
}

fn intersection(a: LayoutRect, b: LayoutRect) -> Option<LayoutRect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let width = (a.x + a.width).min(b.x + b.width) - x;
    let height = (a.y + a.height).min(b.y + b.height) - y;
    (width > 0.0 && height > 0.0).then_some(LayoutRect {
        x,
        y,
        width,
        height,
    })
}

fn rgba(color: Color, opacity: f64) -> [f64; 4] {
    [
        f64::from(color.r) / 255.0,
        f64::from(color.g) / 255.0,
        f64::from(color.b) / 255.0,
        f64::from(color.a) / 255.0 * opacity,
    ]
}

fn over(color: [f64; 4], backdrop: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|channel| color[channel] * color[3] + backdrop[channel] * (1.0 - color[3]))
}

/// The WCAG contrast ratio of two opaque sRGB colours with channels in 0..=1.
pub fn contrast_ratio(a: [f64; 3], b: [f64; 3]) -> f64 {
    let luminance = |rgb: [f64; 3]| {
        let [r, g, b] = rgb.map(|channel| {
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core_elements::normalize_accessibility;

    fn node(tag: &str, key: &str, rect: (f32, f32, f32, f32)) -> WidgetNode {
        let mut node = WidgetNode::new(tag);
        node.set_mesh_key(key);
        node.layout = LayoutRect {
            x: rect.0,
            y: rect.1,
            width: rect.2,
            height: rect.3,
        };
        node
    }

    fn surface(children: Vec<WidgetNode>) -> WidgetNode {
        let mut root = node("box", "root", (0.0, 0.0, 400.0, 400.0));
        root.computed_style.background_color = Color::WHITE;
        root.children = children.into();
        normalize_accessibility(&mut root);
        root
    }

    fn rules(root: &WidgetNode) -> Vec<&'static str> {
        audit_accessibility(root)
            .into_iter()
            .map(|finding| finding.rule)
            .collect()
    }

    fn click(node: &mut WidgetNode) {
        node.event_handlers.insert("click".into(), "open".into());
    }

    #[test]
    fn a_control_needs_a_name_and_a_click_a_keyboard_path() {
        let mut button = node("button", "close", (0.0, 0.0, 40.0, 40.0));
        click(&mut button);
        assert_eq!(rules(&surface(vec![button.clone()])), ["missing_name"]);
        button.attributes.insert(Prop::Title, "Close".into());
        assert!(rules(&surface(vec![button])).is_empty());

        let mut card = node("box", "card", (0.0, 0.0, 40.0, 40.0));
        click(&mut card);
        assert_eq!(
            rules(&surface(vec![card.clone()])),
            ["not_keyboard_reachable"]
        );
        card.attributes.insert(Prop::Tabindex, "0".into());
        assert_eq!(rules(&surface(vec![card])), ["click_without_role"]);
    }

    #[test]
    fn roles_need_their_owner_and_controls_do_not_nest() {
        let mut item = node("box", "item", (0.0, 0.0, 80.0, 40.0));
        item.attributes.insert(Prop::Role, "menuitem".into());
        item.attributes.insert(Prop::AriaLabel, "Open".into());
        item.attributes.insert(Prop::Tabindex, "0".into());
        assert_eq!(rules(&surface(vec![item.clone()])), ["role_without_owner"]);
        let mut menu = node("column", "menu", (0.0, 0.0, 80.0, 40.0));
        menu.attributes.insert(Prop::Role, "menu".into());
        menu.children = vec![item].into();
        assert!(rules(&surface(vec![menu])).is_empty());

        let mut outer = node("button", "outer", (0.0, 0.0, 80.0, 40.0));
        outer.attributes.insert(Prop::AriaLabel, "Row".into());
        let mut inner = node("button", "inner", (0.0, 0.0, 40.0, 40.0));
        inner.attributes.insert(Prop::AriaLabel, "Remove".into());
        outer.children = vec![inner].into();
        assert_eq!(rules(&surface(vec![outer])), ["nested_control"]);
    }

    #[test]
    fn hidden_content_takes_no_focus() {
        let mut row = node("row", "row", (0.0, 0.0, 80.0, 40.0));
        row.attributes.insert(Prop::AriaHidden, "true".into());
        let mut button = node("button", "go", (0.0, 0.0, 40.0, 40.0));
        button.attributes.insert(Prop::AriaLabel, "Go".into());
        row.children = vec![button].into();
        assert_eq!(rules(&surface(vec![row])), ["focusable_in_hidden"]);
    }

    #[test]
    fn faint_text_is_reported_only_when_every_backdrop_fails() {
        let mut text = node("text", "text", (0.0, 0.0, 80.0, 20.0));
        text.attributes.insert(Prop::Content, "Hello".into());
        text.computed_style.font_size = 14.0;
        text.computed_style.color = Color {
            r: 0xaa,
            g: 0xaa,
            b: 0xaa,
            a: 255,
        };
        assert_eq!(rules(&surface(vec![text.clone()])), ["low_contrast"]);

        let mut translucent = surface(vec![text.clone()]);
        translucent.computed_style.background_color.a = 40;
        assert!(rules(&translucent).is_empty());

        text.computed_style.color = Color::BLACK;
        assert!(rules(&surface(vec![text])).is_empty());
    }

    #[test]
    fn a_small_target_is_a_hint_only_when_crowded() {
        let button = |key: &str, x: f32| {
            let mut button = node("button", key, (x, 0.0, 16.0, 16.0));
            button.attributes.insert(Prop::AriaLabel, key.into());
            button
        };
        assert!(rules(&surface(vec![button("a", 0.0), button("b", 40.0)])).is_empty());
        assert_eq!(
            rules(&surface(vec![button("a", 0.0), button("b", 18.0)])),
            ["small_target", "small_target"]
        );
    }

    #[test]
    fn focus_shows_through_an_outline_or_a_changed_paint() {
        let rest = node("button", "a", (0.0, 0.0, 40.0, 40.0));
        let mut focused = rest.clone();
        assert!(!focus_is_visible(&rest, &focused, "a", None));
        focused.computed_style.background_color = Color::BLACK;
        assert!(focus_is_visible(&rest, &focused, "a", None));

        let before = surface(vec![
            rest.clone(),
            node("box", "ring", (0.0, 0.0, 40.0, 40.0)),
        ]);
        let mut after = before.clone();
        after.children[1].computed_style.outline.width = 2.0;
        assert!(focus_is_visible(&before, &after, "a", None));
        assert!(!focus_is_visible(&before, &after, "a", Some("ring")));
    }
}
