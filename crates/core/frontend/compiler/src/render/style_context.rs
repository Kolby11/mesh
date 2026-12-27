use mesh_core_component::PropsBlock;
use mesh_core_component::style::{StyleRule, StyleValue, prop_variable_key};
use mesh_core_elements::{StyleResolver, StyleRuleIndex, StyleVariables, TemplateLocals, VariableStore};
use serde_json;

use super::*;

pub(crate) struct BuildStyleContext<'a, 'theme> {
    pub(super) rules: &'a [StyleRule],
    pub(super) index: BuildStyleRuleIndex<'a>,
    pub(super) resolver: &'a StyleResolver<'theme>,
    pub(super) namespace_handlers: bool,
    /// Content the embedding parent passed to the component being built.
    pub(super) projection: Option<&'a dyn crate::ProjectedContent>,
}

pub(super) enum BuildStyleRuleIndex<'a> {
    Owned(StyleRuleIndex),
    Borrowed(&'a StyleRuleIndex),
}

impl BuildStyleRuleIndex<'_> {
    pub(super) fn as_ref(&self) -> &StyleRuleIndex {
        match self {
            Self::Owned(index) => index,
            Self::Borrowed(index) => index,
        }
    }
}

/// Owned, indexed style rules for a component embedded under a stable host.
///
/// Local component source and its host module's rules are immutable for the
/// lifetime of a compiled catalog. Preparing the combined rules once avoids
/// cloning both rule sets and rebuilding `StyleRuleIndex` on every cache miss.
#[derive(Debug)]
pub struct PreparedComponentStyleRules {
    pub(super) rules: Vec<StyleRule>,
    pub(super) index: StyleRuleIndex,
}

impl PreparedComponentStyleRules {
    pub fn new(component: &mesh_core_component::ComponentFile, host_rules: &[StyleRule]) -> Self {
        let component_rules = component
            .style
            .as_ref()
            .map(|style| style.rules.as_slice())
            .unwrap_or(&[]);
        let mut rules = Vec::with_capacity(host_rules.len() + component_rules.len());
        rules.extend_from_slice(host_rules);
        rules.extend_from_slice(component_rules);
        let index = StyleRuleIndex::new(&rules);
        Self { rules, index }
    }
}

impl<'a, 'theme> BuildStyleContext<'a, 'theme> {
    pub(crate) fn new(rules: &'a [StyleRule], resolver: &'a StyleResolver<'theme>) -> Self {
        Self {
            rules,
            index: BuildStyleRuleIndex::Owned(StyleRuleIndex::new(rules)),
            resolver,
            namespace_handlers: false,
            projection: None,
        }
    }

    pub(crate) fn with_handler_namespacing(mut self, enabled: bool) -> Self {
        self.namespace_handlers = enabled;
        self
    }

    pub(crate) fn with_projection(
        mut self,
        projection: Option<&'a dyn crate::ProjectedContent>,
    ) -> Self {
        self.projection = projection;
        self
    }

    /// The context a component's own markup keeps while it is built inside a
    /// child it was projected into. Handlers always name their instance
    /// there: the nodes sit under another component's wrapper, so an
    /// unqualified handler would no longer mean this one.
    pub(super) fn for_projected_content(&self) -> BuildStyleContext<'_, 'theme> {
        BuildStyleContext {
            rules: self.rules,
            index: BuildStyleRuleIndex::Borrowed(self.index.as_ref()),
            resolver: self.resolver,
            namespace_handlers: true,
            projection: self.projection,
        }
    }

    pub(super) fn from_prepared(
        prepared: &'a PreparedComponentStyleRules,
        resolver: &'a StyleResolver<'theme>,
    ) -> Self {
        Self {
            rules: &prepared.rules,
            index: BuildStyleRuleIndex::Borrowed(&prepared.index),
            resolver,
            namespace_handlers: false,
            projection: None,
        }
    }
}

/// Build the per-instance CSS prop map consumed by `StyleResolver::with_props`.
///
/// Each declared prop resolves to a single value: a `props.<name>` entry in the
/// script `state` (where the shell funnels the precedence-resolved value —
/// default → user setting → instance prop → script write) overrides the declared
/// default. The map is keyed by `prop_variable_key(name)` so `prop(name)`
/// references in `<style>` resolve through the same lookup as `var(--…)`.
pub fn resolve_css_props(
    block: Option<&PropsBlock>,
    state: Option<&dyn VariableStore>,
) -> StyleVariables {
    let Some(block) = block else {
        return StyleVariables::default();
    };
    resolve_css_prop_definitions(&block.props, state)
}

fn resolve_css_prop_definitions(
    definitions: &[mesh_core_component::PropDef],
    state: Option<&dyn VariableStore>,
) -> StyleVariables {
    let mut map = StyleVariables::with_capacity_and_hasher(
        definitions.len(),
        Default::default(),
    );
    // The shell publishes one `props` table in script state (the precedence-
    // resolved value per name); script writes round-trip back into it.
    let props_state_borrowed = state.and_then(|store| store.get_ref("props"));
    let props_state_owned = if props_state_borrowed.is_none() {
        state.and_then(|store| store.get("props"))
    } else {
        None
    };
    let props_state = props_state_borrowed.or(props_state_owned.as_ref());
    for def in definitions {
        let value =
            props_state
                .and_then(|obj| obj.get(&def.name))
                .and_then(
                    |value| match mesh_core_component::json_to_prop_value_ref(value) {
                        Ok(value) => match mesh_core_component::prop_value_to_css(def, &value) {
                            Ok(css) => Some(css),
                            Err(err) => {
                                tracing::warn!(
                                    "invalid runtime value for prop `{}` ignored: {err}",
                                    def.name
                                );
                                None
                            }
                        },
                        Err(err) => {
                            tracing::warn!(
                                "invalid runtime value for prop `{}` ignored: {err}",
                                def.name
                            );
                            None
                        }
                    },
                )
                .or_else(|| {
                    def.default.as_ref().and_then(|value| {
                        match mesh_core_component::prop_value_to_css(def, value) {
                            Ok(css) => Some(css),
                            Err(err) => {
                                tracing::warn!(
                                    "invalid default value for prop `{}` ignored: {err}",
                                    def.name
                                );
                                None
                            }
                        }
                    })
                });
        if let Some(value) = value {
            map.insert(prop_variable_key(&def.name), StyleValue::Literal(value));
        }
    }
    map
}

/// Declare a component instance's resolved props as inline custom properties
/// on the node that roots it. Descendants inherit them, so `prop(name)` in
/// that instance's styles resolves to the instance's own value even when a
/// retained restyle resolves the whole surface against the root's props.
/// Values that cannot sit in an inline declaration are left to the resolver
/// props alone.
pub fn declare_instance_css_props(node: &mut WidgetNode, props: &StyleVariables) {
    let mut declarations = props
        .iter()
        .filter_map(|(key, value)| match value {
            StyleValue::Literal(value)
                if !value.trim().is_empty()
                    && !value.contains([';', '{', '}', '\n', '"', '\'']) =>
            {
                Some(format!("{key}: {}", value.trim()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    if declarations.is_empty() {
        return;
    }
    declarations.sort();
    let mut style = declarations.join("; ");
    if let Some(existing) = node.attributes.get(Prop::Style)
        && !existing.trim().is_empty()
    {
        style.push_str("; ");
        style.push_str(existing);
    }
    node.attributes.insert(Prop::Style, style);
}

/// Refresh the inherited `prop()` declarations of an embedded wrapper.
/// Returns whether its style changed, or `None` if refreshing the wrapper
/// could overwrite an authored declaration.
pub fn refresh_instance_css_props(
    node: &mut WidgetNode,
    definitions: &[mesh_core_component::PropDef],
    state: &dyn VariableStore,
) -> Option<bool> {
    if !node.is_component_wrapper()
        || node.attributes.get(Prop::Style).is_some_and(|style| {
            style.split(';').any(|entry| {
                !entry
                    .trim_start()
                    .starts_with(mesh_core_component::style::PROP_VAR_PREFIX)
            })
        })
    {
        return None;
    }
    let old = node.attributes.remove(Prop::Style);
    let css = resolve_css_prop_definitions(definitions, Some(state));
    declare_instance_css_props(node, &css);
    Some(node.attributes.get(Prop::Style) != old.as_ref())
}

pub(super) struct BoundTemplateStore<'a> {
    pub base: &'a dyn VariableStore,
    pub locals: Option<&'a Arc<TemplateLocals>>,
}

impl VariableStore for BoundTemplateStore<'_> {
    fn get(&self, name: &str) -> Option<serde_json::Value> {
        self.get_ref(name).cloned().or_else(|| self.base.get(name))
    }
    fn get_ref<'a>(&'a self, name: &str) -> Option<&'a serde_json::Value> {
        self.locals
            .and_then(|locals| locals.get(name))
            .or_else(|| self.base.get_ref(name))
    }
    fn keys(&self) -> Vec<String> {
        let mut keys = self.base.keys();
        if let Some(locals) = self.locals {
            keys.extend(locals.keys().cloned());
        }
        keys
    }
    fn template_locals(&self) -> Option<&Arc<TemplateLocals>> {
        self.locals
    }
    fn virtual_window(&self, list_id: &str) -> Option<mesh_core_elements::VirtualRange> {
        self.base.virtual_window(list_id)
    }
    fn virtual_viewport_hint(&self) -> Option<f32> {
        self.base.virtual_viewport_hint()
    }
    fn supports_virtual_windows(&self) -> bool {
        self.base.supports_virtual_windows()
    }
    fn translate(&self, key: &str) -> Option<String> {
        self.base.translate(key)
    }
    fn record_template_service_reads(&self, reads: &[(String, String)]) {
        self.base.record_template_service_reads(reads);
    }
}

pub(super) struct TrackingVariableStore<'a> {
    pub(super) inner: &'a dyn VariableStore,
    pub(super) reads: std::cell::RefCell<Vec<(String, String)>>,
}

impl<'a> TrackingVariableStore<'a> {
    pub(super) fn new(inner: &'a dyn VariableStore) -> Self {
        Self {
            inner,
            reads: std::cell::RefCell::new(Vec::new()),
        }
    }
    pub(super) fn into_reads(self) -> Vec<(String, String)> {
        self.reads.into_inner()
    }

    pub(super) fn record_read(&self, name: &str) {
        let Some(dot_pos) = name.find('.') else {
            return;
        };
        let service = &name[..dot_pos];
        let field = &name[dot_pos + 1..];
        let mut reads = self.reads.borrow_mut();
        if reads.last().is_some_and(|(last_service, last_field)| {
            last_service == service && last_field == field
        }) {
            return;
        }
        if reads.iter().any(|(existing_service, existing_field)| {
            existing_service == service && existing_field == field
        }) {
            return;
        }
        reads.push((service.to_owned(), field.to_owned()));
    }
}

impl VariableStore for TrackingVariableStore<'_> {
    fn get(&self, name: &str) -> Option<serde_json::Value> {
        let result = self.inner.get(name);
        self.record_read(name);
        result
    }
    fn get_ref<'a>(&'a self, name: &str) -> Option<&'a serde_json::Value> {
        let result = self.inner.get_ref(name);
        self.record_read(name);
        result
    }
    fn keys(&self) -> Vec<String> {
        self.inner.keys()
    }
    fn translate(&self, key: &str) -> Option<String> {
        self.inner.translate(key)
    }
    fn template_locals(&self) -> Option<&Arc<TemplateLocals>> {
        self.inner.template_locals()
    }
    fn loop_identity(&self) -> Option<&str> {
        self.inner.loop_identity()
    }
    fn keyed_template_item(&self) -> Option<mesh_core_elements::KeyedTemplateItem> {
        self.inner.keyed_template_item()
    }
    fn virtual_window(&self, list_id: &str) -> Option<mesh_core_elements::VirtualRange> {
        self.inner.virtual_window(list_id)
    }
    fn virtual_viewport_hint(&self) -> Option<f32> {
        self.inner.virtual_viewport_hint()
    }
    fn supports_virtual_windows(&self) -> bool {
        self.inner.supports_virtual_windows()
    }
    fn in_loop(&self) -> bool {
        self.inner.in_loop()
    }
    fn record_template_service_reads(&self, reads: &[(String, String)]) {
        self.reads.borrow_mut().extend_from_slice(reads);
    }
}
