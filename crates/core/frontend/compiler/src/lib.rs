mod accessibility;
mod bindings;
mod compile;
mod render;
mod style;
mod tags;

use mesh_core_component::ComponentFile;
use mesh_core_elements::HandlerTarget;
use mesh_core_elements::Prop;
use mesh_core_elements::{
    AccessibilityInfo, ComponentCompositionProps, EventHandlerCall, LayoutEngine, NodeId,
    StyleContext, StyleResolver, TemplateLocals, VariableStore, WidgetNode, validate_widget_tree,
};
use mesh_core_module::Manifest;
use mesh_core_theme::Theme;

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::sync::Arc;

pub use accessibility::root_accessibility_role;
pub use compile::{
    CompileFrontendError, FrontendDiagnosticCategory, ImportCyclePath, compile_frontend_entrypoint,
    compile_frontend_entrypoint_revision, compile_frontend_module,
    compile_frontend_module_revision, is_frontend_module, validate_component_import_props,
};
pub use render::{
    PreparedComponentStyleRules, TemplateBindingPatch, build_embedded_widget_tree_from_component,
    build_embedded_widget_tree_from_component_with_prepared_styles,
    build_embedded_widget_tree_from_component_with_prepared_styles_and_owner,
    NestedItemLocals, build_widget_tree_from_component, keyed_template_list_member,
    patch_template_bindings, rebind_nested_keyed_item,
    props_settings_schema, refresh_keyed_template_items, refresh_keyed_template_list,
    resolve_css_props,
};
pub use tags::UiTag;

/// Shadows one variable with the current `{#for}` item, delegating the rest.
struct LayeredStore<'a> {
    base: &'a dyn VariableStore,
    item_name: &'a str,
    item_value: &'a serde_json::Value,
    locals: OnceCell<Arc<TemplateLocals>>,
    loop_identity: Option<String>,
    keyed_item: Option<mesh_core_elements::KeyedTemplateItem>,
    origin: Option<mesh_core_elements::LoopOrigin>,
}

impl VariableStore for LayeredStore<'_> {
    fn get(&self, name: &str) -> Option<serde_json::Value> {
        if name == self.item_name {
            Some(self.item_value.clone())
        } else {
            self.base.get(name)
        }
    }

    fn get_ref<'a>(&'a self, name: &str) -> Option<&'a serde_json::Value> {
        if name == self.item_name {
            Some(&self.item_value)
        } else {
            self.base.get_ref(name)
        }
    }

    fn keys(&self) -> Vec<String> {
        let mut keys = self.base.keys();
        if !keys.iter().any(|k| k == self.item_name) {
            keys.push(self.item_name.to_string());
        }
        keys
    }

    fn translate(&self, key: &str) -> Option<String> {
        self.base.translate(key)
    }

    fn template_locals(&self) -> Option<&Arc<TemplateLocals>> {
        Some(self.locals.get_or_init(|| {
            let outer = self.base.template_locals().cloned();
            Arc::new(match self.origin {
                Some(origin) => {
                    TemplateLocals::bind_at(outer, self.item_name, self.item_value.clone(), origin)
                }
                None => TemplateLocals::bind(outer, self.item_name, self.item_value.clone()),
            })
        }))
    }
    fn loop_identity(&self) -> Option<&str> {
        self.loop_identity.as_deref()
    }
    fn keyed_template_item(&self) -> Option<mesh_core_elements::KeyedTemplateItem> {
        self.keyed_item.clone()
    }
    fn in_loop(&self) -> bool {
        true
    }
    fn record_template_service_reads(&self, reads: &[(String, String)]) {
        self.base.record_template_service_reads(reads);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrontendRenderMode {
    Surface,
    Embedded,
}

/// What every row of one keyed loop build is resolved against, besides its
/// item. Rows built under equal inputs from equal items are interchangeable.
pub struct KeyedRowInputs<'a> {
    /// Source offset of the `{#for}` block within its component.
    pub loop_start: usize,
    /// Address of the loop's template node; a recompiled component has another.
    pub template: usize,
    pub parent_style: &'a mesh_core_elements::ComputedStyle,
    pub container: mesh_core_elements::StyleContext,
    /// Fingerprint of the instance's `prop()` values.
    pub style_props: u64,
    /// Address of the style rules the rows match.
    pub style_rules: usize,
    pub namespace_handlers: bool,
    /// A windowed build gives rows set positions and no keyed-patch
    /// bindings, so its rows differ from those of a full build.
    pub windowed: bool,
}

pub trait FrontendCompositionResolver {
    /// Start a keyed loop whose rows depend only on their item. Returns
    /// whether rows built before may be reused and new ones remembered; the
    /// loop then ends with [`Self::end_keyed_rows`].
    fn begin_keyed_rows(&self, _instance_key: &str, _inputs: &KeyedRowInputs<'_>) -> bool {
        false
    }

    /// The nodes built earlier for `row` from an item equal to `item`.
    fn reuse_keyed_row(
        &self,
        _instance_key: &str,
        _loop_start: usize,
        _row: &str,
        _item: &serde_json::Value,
    ) -> Option<Vec<WidgetNode>> {
        None
    }

    /// Remember the nodes just built for `row`, after a
    /// [`Self::reuse_keyed_row`] that found none.
    fn store_keyed_row(
        &self,
        _instance_key: &str,
        _loop_start: usize,
        _row: &str,
        _item: &serde_json::Value,
        _nodes: &[WidgetNode],
    ) {
    }

    fn end_keyed_rows(&self, _instance_key: &str, _loop_start: usize) {}

    fn bind_handler_expression(
        &self,
        _instance_key: &str,
        _expression: &mesh_core_expression::CompiledExpression,
        _locals: &serde_json::Map<String, serde_json::Value>,
        _source: &str,
        _call_binding: bool,
    ) -> Option<HandlerTarget> {
        None
    }

    fn evaluate_template_expression(
        &self,
        instance_key: &str,
        expression: &mesh_core_expression::CompiledExpression,
        locals: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<TemplateExpressionResult>;

    /// Evaluate with the bindings of the enclosing `{#for}` iterations. The
    /// default passes the bindings the expression names to
    /// [`Self::evaluate_template_expression`].
    fn evaluate_template_expression_in(
        &self,
        instance_key: &str,
        expression: &mesh_core_expression::CompiledExpression,
        locals: Option<&Arc<TemplateLocals>>,
    ) -> Option<TemplateExpressionResult> {
        let locals = locals
            .map(|locals| locals.select(expression.referenced_identifiers()))
            .unwrap_or_default();
        self.evaluate_template_expression(instance_key, expression, &locals)
    }

    /// Resolve a loop source, allowing the renderer to borrow a window of a
    /// cached array while preserving the normal expression's service reads.
    fn evaluate_template_iterable(
        &self,
        instance_key: &str,
        expression: &mesh_core_expression::CompiledExpression,
        locals: Option<&Arc<TemplateLocals>>,
    ) -> Option<TemplateExpressionResult<Arc<serde_json::Value>>> {
        let result = self.evaluate_template_expression_in(instance_key, expression, locals)?;
        if result.failed {
            return None;
        }
        Some(TemplateExpressionResult {
            value: Arc::new(result.value),
            service_reads: result.service_reads,
            failed: false,
        })
    }

    /// Build an imported component. A resolver that only evaluates
    /// expressions, such as a preview evaluator, renders none.
    #[allow(clippy::too_many_arguments)]
    fn render_import(
        &self,
        _host: &Manifest,
        _host_instance_key: &str,
        _owner_source_path: Option<&std::path::Path>,
        _alias: &str,
        _source_ordinal: usize,
        _duplicate_ordinal: Option<usize>,
        _repeated_by_loop: bool,
        _loop_identity: Option<&str>,
        _props: &ComponentCompositionProps,
        _prop_handler_calls: &BTreeMap<String, EventHandlerCall>,
        _projection: Option<&dyn ProjectedContent>,
        _container_width: f32,
        _container_height: f32,
    ) -> Option<WidgetNode> {
        None
    }

    /// Build slot contributions; an expression-only resolver renders none.
    #[allow(clippy::too_many_arguments)]
    fn render_slot(
        &self,
        _host: &Manifest,
        _host_instance_key: &str,
        _extension_point: Option<&str>,
        _slot_name: Option<&str>,
        _customizable: bool,
        _container_width: f32,
        _container_height: f32,
    ) -> Vec<WidgetNode> {
        Vec::new()
    }
}

/// Content a parent placed between an imported component's tags.
///
/// It stays in the parent's scope: its expressions, handlers, loop locals,
/// module styles and nested imports resolve against the parent instance. The
/// child decides only where it lands, so the content is built when the
/// child's `<slot>` is reached and inherits from that position.
pub trait ProjectedContent {
    /// Append the content for `slot` beneath an outlet whose parent has
    /// `parent_style`. Returns `false` when the parent filled no such slot,
    /// which leaves the outlet to its fallback children.
    fn render_slot(
        &self,
        slot: &str,
        parent_style: Option<&mesh_core_elements::ComputedStyle>,
        container: StyleContext,
        output: &mut Vec<WidgetNode>,
    ) -> bool;
}

pub struct TemplateExpressionResult<T = serde_json::Value> {
    pub value: T,
    pub service_reads: Vec<(String, String)>,
    pub failed: bool,
}

/// The distinct `{#for}` item names declared anywhere in the component template.
pub fn collect_template_loop_variables(component: &ComponentFile) -> Vec<String> {
    use mesh_core_component::template::TemplateNode;
    fn visit(nodes: &[TemplateNode], names: &mut Vec<String>) {
        for node in nodes {
            match node {
                TemplateNode::Element(element) => visit(&element.children, names),
                TemplateNode::Component(component) => visit(&component.children, names),
                TemplateNode::If(branch) => {
                    visit(&branch.then_children, names);
                    visit(&branch.else_children, names);
                }
                TemplateNode::For(repeat) => {
                    if !names.contains(&repeat.item_name) {
                        names.push(repeat.item_name.clone());
                    }
                    visit(&repeat.children, names);
                }
                _ => {}
            }
        }
    }
    let mut names = Vec::new();
    if let Some(template) = &component.template {
        visit(&template.root, &mut names);
    }
    names
}

pub fn collect_template_expressions(
    component: &ComponentFile,
) -> Vec<mesh_core_expression::SharedCompiledExpression> {
    use mesh_core_component::template::{AttributeValue, TemplateNode};
    fn visit(
        nodes: &[TemplateNode],
        expressions: &mut Vec<mesh_core_expression::SharedCompiledExpression>,
    ) {
        for node in nodes {
            match node {
                TemplateNode::Element(element) => {
                    if let Ok(Some(lowered)) = bindings::lower_value_bindings(element) {
                        for attr in &lowered.attributes {
                            if let AttributeValue::EventHandlerExpression { expression, .. } =
                                &attr.value
                            {
                                if !expressions
                                    .iter()
                                    .any(|existing| existing.source() == expression.source())
                                {
                                    expressions.push(expression.clone());
                                }
                            }
                        }
                    }
                    visit(&element.children, expressions);
                }
                TemplateNode::Component(component) => visit(&component.children, expressions),
                TemplateNode::If(branch) => {
                    visit(&branch.then_children, expressions);
                    visit(&branch.else_children, expressions);
                }
                TemplateNode::For(repeat) => visit(&repeat.children, expressions),
                _ => {}
            }
        }
    }
    let mut expressions = component.template_expressions.clone();
    if let Some(template) = &component.template {
        visit(&template.root, &mut expressions);
    }
    expressions
}

/// Only native, fixed-shape bodies can reuse their binding targets after an
/// item changes. Structural consumers and captured handler arguments rebuild.
fn patchable_keyed_loop(repetition: &mesh_core_component::template::ForNode) -> bool {
    use mesh_core_component::template::{AttributeValue, TemplateNode};
    fn native(nodes: &[TemplateNode]) -> bool {
        nodes.iter().all(|node| match node {
            TemplateNode::Element(element) => {
                element.attributes.iter().all(|attribute| {
                    // The patch re-binds handler expressions to refreshed locals.
                    if matches!(
                        attribute.value,
                        AttributeValue::EventHandlerExpression { .. }
                    ) {
                        return true;
                    }
                    !attribute.name.starts_with("on")
                        && !matches!(
                            attribute.value,
                            AttributeValue::InstanceBinding(_)
                                | AttributeValue::TwoWayBinding(_)
                                | AttributeValue::EventHandlerExpression { .. }
                                | AttributeValue::EventHandlerCall { .. }
                        )
                }) && native(&element.children)
            }
            TemplateNode::Text(_) | TemplateNode::Expr(_) => true,
            TemplateNode::For(inner) => inner.key.is_some() && native(&inner.children),
            _ => false,
        })
    }
    repetition.key.is_some()
        && repetition
            .children
            .iter()
            .any(|node| matches!(node, TemplateNode::Element(_) | TemplateNode::Expr(_)))
        && native(&repetition.children)
}

/// Whether a keyed loop's body repeats anything itself.
/// What a keyed loop's rows may be remembered under: `Some` when every
/// expression in the body reads only the loop item and calls nothing, so a
/// built row is a function of its item and of the loop's style inputs. The
/// returned names are the body's plain event handlers, which a build resolves
/// through script state.
fn item_pure_keyed_loop(
    repetition: &mesh_core_component::template::ForNode,
) -> Option<Vec<&str>> {
    use mesh_core_component::template::{AttributeValue, TemplateNode};
    fn reads_item(source: &str, item: &str) -> bool {
        mesh_core_expression::compile_expression(source).is_ok_and(|expression| {
            !expression.calls_function()
                && expression
                    .referenced_identifiers()
                    .iter()
                    .all(|name| name == item)
        })
    }
    fn visit<'a>(nodes: &'a [TemplateNode], item: &str, handlers: &mut Vec<&'a str>) -> bool {
        nodes.iter().all(|node| match node {
            TemplateNode::Element(element) => {
                // These build an open-state binding or a promoted wrapper.
                !matches!(element.tag.as_str(), "popover" | "dialog" | "sheet" | "menu")
                    && element.attributes.iter().all(|attribute| match &attribute.value {
                        AttributeValue::Static(_) => true,
                        AttributeValue::Binding(source) => {
                            !attribute.name.starts_with("on")
                                && reads_item(source, item)
                        }
                        AttributeValue::EventHandler(handler) => {
                            handlers.push(handler);
                            true
                        }
                        AttributeValue::EventHandlerCall { handler, args } => {
                            handlers.push(handler);
                            args.iter().all(|source| reads_item(source, item))
                        }
                        // A reference is bound when the row is built and its
                        // reassignment advances the context's callback epoch;
                        // a deferred call evaluates at dispatch.
                        AttributeValue::EventHandlerExpression {
                            expression,
                            call_binding,
                            ..
                        } => expression.is_reference() || *call_binding,
                        AttributeValue::TwoWayBinding(_) | AttributeValue::InstanceBinding(_) => {
                            false
                        }
                    })
                    && visit(&element.children, item, handlers)
            }
            TemplateNode::Text(_) => true,
            TemplateNode::Expr(expression) => reads_item(&expression.expression, item),
            TemplateNode::If(branch) => {
                reads_item(&branch.condition, item)
                    && visit(&branch.then_children, item, handlers)
                    && visit(&branch.else_children, item, handlers)
            }
            TemplateNode::For(_) | TemplateNode::Component(_) | TemplateNode::Slot(_) => false,
        })
    }
    let item = repetition.item_name.as_str();
    let mut handlers = Vec::new();
    (repetition.key.as_deref().is_some_and(|key| reads_item(key, item))
        && visit(&repetition.children, item, &mut handlers))
    .then_some(handlers)
}

fn keyed_loop_has_nested_loops(repetition: &mesh_core_component::template::ForNode) -> bool {
    use mesh_core_component::template::TemplateNode;
    fn any_loop(nodes: &[TemplateNode]) -> bool {
        nodes.iter().any(|node| match node {
            TemplateNode::For(_) => true,
            TemplateNode::Element(element) => any_loop(&element.children),
            _ => false,
        })
    }
    any_loop(&repetition.children)
}

/// The keyed loops inside a nested keyed loop's items, outermost first, when
/// every one's iterable and key read only loop variables. Their key sequences
/// are then a function of the outer item alone.
fn nested_keyed_loops(
    repetition: &mesh_core_component::template::ForNode,
) -> Option<Arc<[mesh_core_elements::InnerKeyedLoop]>> {
    use mesh_core_component::template::{ForNode, TemplateNode};
    fn reads_only(source: &str, names: &[&str]) -> bool {
        mesh_core_expression::compile_expression(source).is_ok_and(|expression| {
            expression
                .referenced_identifiers()
                .iter()
                .all(|name| names.contains(&name.as_str()))
        })
    }
    fn visit<'a>(
        nodes: &'a [TemplateNode],
        parent: Option<usize>,
        names: &mut Vec<&'a str>,
        out: &mut Vec<mesh_core_elements::InnerKeyedLoop>,
    ) -> Option<()> {
        for node in nodes {
            match node {
                TemplateNode::Element(element) => visit(&element.children, parent, names, out)?,
                TemplateNode::For(ForNode {
                    item_name,
                    iterable,
                    key: Some(key),
                    window: None,
                    children,
                    span,
                    ..
                }) => {
                    if !reads_only(iterable, names) {
                        return None;
                    }
                    names.push(item_name.as_str());
                    if !reads_only(key, names) {
                        return None;
                    }
                    let index = out.len();
                    out.push(mesh_core_elements::InnerKeyedLoop {
                        loop_start: span.start,
                        parent,
                        item_name: item_name.clone(),
                        iterable: iterable.trim().to_owned(),
                        key: key.clone(),
                    });
                    visit(children, Some(index), names, out)?;
                    names.pop();
                }
                TemplateNode::For(_) => return None,
                _ => {}
            }
        }
        Some(())
    }
    let mut out = Vec::new();
    visit(
        &repetition.children,
        None,
        &mut vec![repetition.item_name.as_str()],
        &mut out,
    )?;
    Some(out.into())
}

/// Count child-prop source occurrences so an element binding cannot mask an
/// unsupported or currently absent component boundary reading the same source.
pub fn collect_component_prop_binding_counts(
    component: &ComponentFile,
) -> std::collections::HashMap<String, usize> {
    use mesh_core_component::template::{AttributeValue, TemplateNode};
    fn visit(nodes: &[TemplateNode], counts: &mut std::collections::HashMap<String, usize>) {
        for node in nodes {
            match node {
                TemplateNode::Component(component) => {
                    for attribute in &component.props {
                        if !attribute.name.starts_with("on")
                            && let AttributeValue::Binding(source) = &attribute.value
                        {
                            *counts.entry(source.trim().to_owned()).or_default() += 1;
                        }
                    }
                    visit(&component.children, counts);
                }
                TemplateNode::Element(element) => visit(&element.children, counts),
                TemplateNode::If(branch) => {
                    visit(&branch.then_children, counts);
                    visit(&branch.else_children, counts);
                }
                TemplateNode::For(repeat) => visit(&repeat.children, counts),
                _ => {}
            }
        }
    }
    let mut counts = std::collections::HashMap::new();
    if let Some(template) = &component.template {
        visit(&template.root, &mut counts);
    }
    counts
}

/// Expressions whose consumers require template evaluation rather than a
/// property patch, even when the same source also occurs in an element binding.
pub fn collect_unpatchable_template_expressions(component: &ComponentFile) -> HashSet<String> {
    use mesh_core_component::template::{Attribute, AttributeValue, TemplateNode};
    fn attributes(attributes: &[Attribute], all: bool, out: &mut HashSet<String>) {
        for attribute in attributes {
            match &attribute.value {
                AttributeValue::Binding(source) | AttributeValue::TwoWayBinding(source)
                    if all || attribute.name.starts_with("on") =>
                {
                    out.insert(source.trim().to_owned());
                }
                AttributeValue::EventHandlerExpression { expression, .. } => {
                    out.insert(expression.source().to_owned());
                }
                AttributeValue::EventHandlerCall { args, .. } => {
                    out.extend(args.iter().map(|source| source.trim().to_owned()));
                }
                _ => {}
            }
        }
    }
    fn visit(nodes: &[TemplateNode], unkeyed: bool, out: &mut HashSet<String>) {
        for node in nodes {
            match node {
                TemplateNode::Element(element) => {
                    attributes(&element.attributes, unkeyed, out);
                    if let Ok(Some(lowered)) = bindings::lower_value_bindings(element) {
                        attributes(&lowered.attributes, unkeyed, out);
                    }
                    visit(&element.children, unkeyed, out);
                }
                TemplateNode::Component(component) => {
                    attributes(&component.props, unkeyed || component.repeated_by_loop, out);
                    for attribute in &component.props {
                        if let AttributeValue::TwoWayBinding(source) = &attribute.value {
                            out.insert(source.trim().to_owned());
                        }
                    }
                    visit(&component.children, unkeyed, out);
                }
                TemplateNode::If(condition) => {
                    out.insert(condition.condition.trim().to_owned());
                    visit(&condition.then_children, unkeyed, out);
                    visit(&condition.else_children, unkeyed, out);
                }
                TemplateNode::For(repetition) => {
                    if unkeyed || !patchable_keyed_loop(repetition) {
                        out.insert(repetition.iterable.trim().to_owned());
                    }
                    out.extend(repetition.key.iter().map(|source| source.trim().to_owned()));
                    visit(
                        &repetition.children,
                        unkeyed || !patchable_keyed_loop(repetition),
                        out,
                    );
                }
                TemplateNode::Expr(expression) if unkeyed => {
                    out.insert(expression.expression.trim().to_owned());
                }
                _ => {}
            }
        }
    }
    let mut out = HashSet::new();
    if let Some(template) = &component.template {
        visit(&template.root, false, &mut out);
    }
    out
}

#[derive(Debug, Clone)]
pub struct CompiledFrontendModule {
    pub manifest: Manifest,
    pub source_path: PathBuf,
    pub component: std::sync::Arc<ComponentFile>,
    /// The normalized public `<props>` declarations published at the compiled
    /// component boundary. Private declarations never cross an import.
    pub public_props: Vec<mesh_core_component::PropDef>,
    /// Owner-scoped records keyed by canonical owner/alias/target identities.
    ///
    /// Compiler-produced entries use only these scoped keys. The public map
    /// remains a compatibility surface for hand-built test fixtures, whose
    /// legacy alias-only entries are resolved only when no scoped record is
    /// available.
    pub local_components:
        std::collections::HashMap<String, std::sync::Arc<mesh_core_component::ComponentFile>>,
    /// Explicit component module imports. Direct imports use their alias;
    /// recursive imports use a canonical owner-scoped key.
    pub module_component_imports: std::collections::HashMap<String, String>,
    /// Every `.mesh` file that contributed, entrypoint and imports alike. The
    /// hot-reload watcher mtimes each, so editing any one triggers a recompile.
    pub watched_paths: Vec<PathBuf>,
    /// Source bytes consumed by the compiler, keyed by their resolved path.
    pub source_bytes: std::collections::HashMap<PathBuf, Vec<u8>>,
}

impl CompiledFrontendModule {
    /// Return the published public prop schema, with a compatibility fallback
    /// for hand-built compiled fixtures from older callers.
    pub fn public_prop_schema(&self) -> Vec<mesh_core_component::PropDef> {
        if !self.public_props.is_empty() || self.component.props.is_none() {
            self.public_props.clone()
        } else {
            mesh_core_component::normalized_public_prop_schema(self.component.props.as_ref())
        }
    }
}

/// An immutable, content-addressed compilation result.
///
/// The compiler still exposes [`CompiledFrontendModule`] for tree-building and
/// compatibility with hand-built fixtures. Production catalog publication
/// uses this wrapper so a compiled root can be shared across catalog snapshots
/// without exposing a mutable compilation to readers. The revision changes
/// whenever the normalized manifest or one of the watched source files
/// changes.
#[derive(Debug, Clone)]
pub struct CompiledFrontendRevision {
    revision: u64,
    compiled: Arc<CompiledFrontendModule>,
}

impl CompiledFrontendRevision {
    pub fn new(revision: u64, compiled: CompiledFrontendModule) -> Self {
        Self {
            revision,
            compiled: Arc::new(compiled),
        }
    }

    pub fn from_module(compiled: CompiledFrontendModule) -> Self {
        let revision = compiled_revision(&compiled);
        Self::new(revision, compiled)
    }

    pub const fn revision(&self) -> u64 {
        self.revision
    }

    pub fn as_module(&self) -> &CompiledFrontendModule {
        &self.compiled
    }

    /// Copy-on-write access is retained for older fixture builders. Runtime
    /// and catalog consumers only receive the shared immutable reference.
    pub fn make_mut(&mut self) -> &mut CompiledFrontendModule {
        Arc::make_mut(&mut self.compiled)
    }
}

impl Deref for CompiledFrontendRevision {
    type Target = CompiledFrontendModule;

    fn deref(&self) -> &Self::Target {
        self.as_module()
    }
}

impl DerefMut for CompiledFrontendRevision {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.make_mut()
    }
}

fn compiled_revision(compiled: &CompiledFrontendModule) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_vec(&compiled.manifest)
        .expect("normalized module manifests serialize")
        .hash(&mut hasher);
    let mut paths: Vec<_> = compiled.source_bytes.keys().collect();
    paths.sort();
    for path in paths {
        path.hash(&mut hasher);
        compiled.source_bytes[path].hash(&mut hasher);
    }
    hasher.finish()
}

/// The resolved local component selected by an owner-scoped import binding.
///
/// `local_components` remains a compatibility index for callers that construct
/// compiled fixtures by hand. Compiler-produced modules resolve through the
/// canonical, owner-scoped records encoded in that index instead.
#[derive(Debug, Clone)]
pub struct ResolvedLocalComponent {
    pub source_path: PathBuf,
    pub component: std::sync::Arc<ComponentFile>,
}

/// The reserved local alias a named component export is compiled under. No
/// template can write it as a tag.
pub(crate) fn component_export_alias(name: &str) -> String {
    format!("export:{name}")
}

pub(crate) fn component_uses_tag(component: &ComponentFile, alias: &str) -> bool {
    let mut tags = Vec::new();
    if let Some(template) = &component.template {
        render::collect_component_tags(&template.root, &mut tags);
    }
    tags.iter().any(|tag| tag == alias)
}

/// Split a component import target into the module id and, for a named
/// component export (`@scope/name/export`), the export name.
pub fn split_component_import_target(target: &str) -> (&str, Option<&str>) {
    match mesh_core_component::parser::split_module_path(target) {
        Some((module, export)) => (module, Some(export)),
        None => (target, None),
    }
}

/// The `require` specifiers in `component` that name components of other
/// modules: `@scope/name`, or `@scope/name/export` bound to a name the template
/// uses as a tag. They win over a Luau library file the same module provides
/// under that specifier.
pub fn component_import_specifiers(component: &ComponentFile) -> Vec<String> {
    component
        .imports
        .iter()
        .filter_map(|import| match &import.target {
            mesh_core_component::ComponentImportTarget::ComponentModule(module) => {
                Some(module.clone())
            }
            mesh_core_component::ComponentImportTarget::ModulePath { module, path }
                if component_uses_tag(component, &import.alias) =>
            {
                Some(format!("{module}/{path}"))
            }
            _ => None,
        })
        .collect()
}

const SCOPED_LOCAL_COMPONENT_PREFIX: &str = "\0mesh-local\0";
const SCOPED_MODULE_IMPORT_PREFIX: &str = "\0mesh-module\0";

pub(crate) fn scoped_local_component_key(
    owner: &std::path::Path,
    alias: &str,
    target: &std::path::Path,
) -> String {
    format!(
        "{SCOPED_LOCAL_COMPONENT_PREFIX}{}\0{}\0{}",
        owner.display(),
        alias,
        target.display()
    )
}

pub(crate) fn scoped_module_import_key(owner: &std::path::Path, alias: &str) -> String {
    format!(
        "{SCOPED_MODULE_IMPORT_PREFIX}{}\0{}",
        owner.display(),
        alias
    )
}

impl CompiledFrontendModule {
    /// Resolve a local import in the namespace of the component that authored
    /// it. The fallback is intentionally retained for older hand-built test
    /// fixtures that only populate `local_components`.
    pub fn local_component_for(
        &self,
        owner_source_path: Option<&std::path::Path>,
        alias: &str,
    ) -> Option<ResolvedLocalComponent> {
        let owner = owner_source_path.unwrap_or(&self.source_path);
        let mut scoped = self.local_components.iter().filter(|(key, _)| {
            scoped_local_component_parts(key).is_some_and(|(key_owner, key_alias, _)| {
                key_owner == owner.to_string_lossy().as_ref() && key_alias == alias
            })
        });
        if let Some((key, component)) = scoped.next() {
            // A compiler-produced catalog cannot contain this state because
            // insertion rejects a second target for one owner/alias. Treat a
            // malformed hand-built catalog as unresolved instead of choosing
            // an arbitrary HashMap entry.
            if scoped.next().is_some() {
                return None;
            }
            let target =
                scoped_local_component_parts(key).map(|(_, _, target)| PathBuf::from(target))?;
            return Some(ResolvedLocalComponent {
                source_path: target,
                component: component.clone(),
            });
        }

        if owner != self.source_path {
            return None;
        }
        self.local_components
            .get(alias)
            .map(|component| ResolvedLocalComponent {
                source_path: self
                    .watched_paths
                    .iter()
                    .find(|path| path.file_stem().and_then(|stem| stem.to_str()) == Some(alias))
                    .cloned()
                    .unwrap_or_else(|| self.source_path.clone()),
                component: component.clone(),
            })
    }

    /// Return a module import from its owner's namespace, without allowing a
    /// same alias in another recursive owner to shadow it.
    pub fn component_module_for(
        &self,
        owner_source_path: Option<&std::path::Path>,
        alias: &str,
    ) -> Option<String> {
        self.component_import_target_for(owner_source_path, alias)
            .map(|target| split_component_import_target(target).0.to_string())
    }

    /// The named export an alias imports, or `None` when it imports the
    /// module's default component or nothing.
    pub fn component_export_for(
        &self,
        owner_source_path: Option<&std::path::Path>,
        alias: &str,
    ) -> Option<String> {
        self.component_import_target_for(owner_source_path, alias)
            .and_then(|target| split_component_import_target(target).1)
            .map(str::to_string)
    }

    fn component_import_target_for(
        &self,
        owner_source_path: Option<&std::path::Path>,
        alias: &str,
    ) -> Option<&String> {
        if let Some(owner) = owner_source_path {
            let key = scoped_module_import_key(owner, alias);
            if let Some(target) = self.module_component_imports.get(&key) {
                return Some(target);
            }
        }
        if owner_source_path.is_some_and(|owner| owner != self.source_path) {
            return None;
        }
        self.module_component_imports.get(alias)
    }

    /// Ids of the modules this root imports components from, default or
    /// named. An id repeats when several aliases import from one module.
    pub fn imported_module_ids(&self) -> impl Iterator<Item = &str> {
        self.module_component_imports
            .values()
            .map(|target| split_component_import_target(target).0)
    }

    /// A named component export of this module (`mesh.provides.components`).
    /// Only a module's primary root carries them.
    pub fn component_export(&self, name: &str) -> Option<ResolvedLocalComponent> {
        self.local_component_for(None, &component_export_alias(name))
    }

    pub fn component_export_names(&self) -> Vec<&str> {
        self.manifest
            .exports
            .components
            .keys()
            .map(String::as_str)
            .collect()
    }

    /// Whether this compiled root owns the component source path. This lets a
    /// contribution root and a primary root use the same local alias safely.
    pub fn owns_component_path(&self, source_path: &std::path::Path) -> bool {
        self.source_path == source_path
            || self.local_components.keys().any(|key| {
                scoped_local_component_parts(key)
                    .map(|(owner, _, _)| PathBuf::from(owner))
                    .is_some_and(|owner| owner == source_path)
            })
    }

    /// Whether `alias` is a local component in the requested owner scope.
    /// Compiler-produced records are always checked through the canonical
    /// owner key; alias-only fixtures are accepted only for the root scope.
    pub fn has_local_component(
        &self,
        owner_source_path: Option<&std::path::Path>,
        alias: &str,
    ) -> bool {
        self.local_component_for(owner_source_path, alias).is_some()
    }

    /// Resolve the component that authored a node by its canonical source path.
    pub fn component_at_source(&self, source: &std::path::Path) -> Option<&ComponentFile> {
        if self.source_path == source {
            return Some(&self.component);
        }
        self.local_components.iter().find_map(|(key, component)| {
            scoped_local_component_parts(key)
                .filter(|(_, _, target)| std::path::Path::new(target) == source)
                .map(|_| &**component)
        })
    }

    /// Iterate the recursive local-component records, falling back to the
    /// compatibility alias index for manually assembled fixtures.
    pub fn all_local_components(&self) -> Vec<&ComponentFile> {
        let mut scoped = self
            .local_components
            .iter()
            .filter(|(key, _)| scoped_local_component_parts(key).is_some())
            .collect::<Vec<_>>();
        scoped.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
        let scoped = scoped
            .into_iter()
            .map(|(_, component)| &**component)
            .collect::<Vec<_>>();
        if scoped.is_empty() {
            self.local_components
                .values()
                .map(|component| &**component)
                .collect()
        } else {
            scoped
        }
    }

    /// Return each recursively imported component together with the canonical
    /// source path of the component that owns its import namespace.
    pub fn local_component_sources(&self) -> Vec<(PathBuf, &ComponentFile)> {
        let mut records = self
            .local_components
            .iter()
            .filter_map(|(key, component)| {
                scoped_local_component_parts(key)
                    .map(|(owner, _, _)| (PathBuf::from(owner), &**component))
            })
            .collect::<Vec<_>>();
        records.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
        if records.is_empty() {
            records.extend(
                self.local_components
                    .values()
                    .map(|component| (self.source_path.clone(), &**component)),
            );
        }
        records
    }
}

fn scoped_local_component_parts(key: &str) -> Option<(&str, &str, &str)> {
    let value = key.strip_prefix(SCOPED_LOCAL_COMPONENT_PREFIX)?;
    let mut parts = value.split('\0');
    let owner = parts.next()?;
    let alias = parts.next()?;
    let target = parts.next()?;
    parts.next().is_none().then_some((owner, alias, target))
}

impl CompiledFrontendModule {
    pub fn surface_id(&self) -> &str {
        &self.manifest.package.id
    }

    pub fn build_preview_tree(&self, theme: &Theme, width: u32, height: u32) -> WidgetNode {
        self.build_tree_with_state(
            theme,
            width,
            height,
            None,
            FrontendRenderMode::Surface,
            &self.manifest.package.id,
            None,
            None,
        )
    }

    /// Build the surface tree for `state`, evaluating template expressions
    /// with `evaluator`. The compiler has no script runtime of its own: the
    /// component host provides a Luau evaluator for previews.
    pub fn build_preview_tree_with_state(
        &self,
        theme: &Theme,
        width: u32,
        height: u32,
        state: &dyn VariableStore,
        evaluator: &dyn FrontendCompositionResolver,
    ) -> WidgetNode {
        self.build_tree_with_state(
            theme,
            width,
            height,
            Some(state),
            FrontendRenderMode::Surface,
            &self.manifest.package.id,
            Some(evaluator),
            None,
        )
    }

    pub fn build_tree_with_state(
        &self,
        theme: &Theme,
        width: u32,
        height: u32,
        state: Option<&dyn VariableStore>,
        mode: FrontendRenderMode,
        instance_key: &str,
        composition: Option<&dyn FrontendCompositionResolver>,
        measurer: Option<&dyn mesh_core_elements::TextMeasurer>,
    ) -> WidgetNode {
        self.build_tree_with_state_inner(
            theme,
            width,
            height,
            state,
            mode,
            instance_key,
            composition,
            measurer,
            None,
            false,
            None,
        )
    }

    /// Build this module embedded in a host that passed `projection` between
    /// its tags; the template's `<slot>` outlets render it.
    #[allow(clippy::too_many_arguments)]
    pub fn build_embedded_tree_with_projection(
        &self,
        theme: &Theme,
        width: u32,
        height: u32,
        state: Option<&dyn VariableStore>,
        instance_key: &str,
        composition: Option<&dyn FrontendCompositionResolver>,
        measurer: Option<&dyn mesh_core_elements::TextMeasurer>,
        projection: Option<&dyn ProjectedContent>,
    ) -> WidgetNode {
        self.build_tree_with_state_inner(
            theme,
            width,
            height,
            state,
            FrontendRenderMode::Embedded,
            instance_key,
            composition,
            measurer,
            None,
            false,
            projection,
        )
    }

    /// Rebuild only `rebuild_node_ids`, reusing clean native subtrees from
    /// `previous`. Callers must gate this to statically shaped templates;
    /// component references still execute so memo side effects stay correct.
    #[allow(clippy::too_many_arguments)]
    pub fn build_tree_with_state_selective(
        &self,
        theme: &Theme,
        width: u32,
        height: u32,
        state: Option<&dyn VariableStore>,
        mode: FrontendRenderMode,
        instance_key: &str,
        composition: Option<&dyn FrontendCompositionResolver>,
        measurer: Option<&dyn mesh_core_elements::TextMeasurer>,
        previous: &WidgetNode,
        rebuild_node_ids: &HashSet<NodeId>,
    ) -> WidgetNode {
        self.build_tree_with_state_inner(
            theme,
            width,
            height,
            state,
            mode,
            instance_key,
            composition,
            measurer,
            Some((previous, rebuild_node_ids)),
            false,
            None,
        )
    }

    /// Build a surface for a host that will annotate, restyle, lay out and
    /// normalize it before use. Geometry here is provisional; previews should
    /// use `build_tree_with_state` instead. Selective builds require the same
    /// statically shaped template guard as `build_tree_with_state_selective`.
    #[allow(clippy::too_many_arguments)]
    pub fn build_tree_for_finalization(
        &self,
        theme: &Theme,
        width: u32,
        height: u32,
        state: Option<&dyn VariableStore>,
        instance_key: &str,
        composition: &dyn FrontendCompositionResolver,
        selective: Option<(&WidgetNode, &HashSet<NodeId>)>,
    ) -> WidgetNode {
        self.build_tree_with_state_inner(
            theme,
            width,
            height,
            state,
            FrontendRenderMode::Surface,
            instance_key,
            Some(composition),
            None,
            selective,
            true,
            None,
        )
    }

    pub fn supports_selective_service_build(&self) -> bool {
        self.component
            .template
            .as_ref()
            .is_none_or(|template| !render::template_has_dynamic_structure(&template.root))
    }

    #[allow(clippy::too_many_arguments)]
    fn build_tree_with_state_inner(
        &self,
        theme: &Theme,
        width: u32,
        height: u32,
        state: Option<&dyn VariableStore>,
        mode: FrontendRenderMode,
        instance_key: &str,
        composition: Option<&dyn FrontendCompositionResolver>,
        measurer: Option<&dyn mesh_core_elements::TextMeasurer>,
        selective: Option<(&WidgetNode, &HashSet<NodeId>)>,
        defer_layout: bool,
        projection: Option<&dyn ProjectedContent>,
    ) -> WidgetNode {
        let _source_path_guard = render::ComponentSourcePathGuard::enter(Some(&self.source_path));
        let mut root = WidgetNode::new("surface");
        root.attributes
            .insert(Prop::Id, self.manifest.package.id.clone());
        root.computed_style = match mode {
            FrontendRenderMode::Surface => {
                style::surface_style(theme, &self.manifest.package.id, width, height)
            }
            FrontendRenderMode::Embedded => style::embedded_root_style(theme),
        };
        root.computed_style.context = mesh_core_elements::style::ambient_context();

        if let Some(accessibility) = &self.manifest.accessibility {
            if let Some(role) = accessibility.role.as_deref() {
                root.accessibility.role = accessibility::parse_accessibility_role(role);
            }
            root.accessibility.label = accessibility.label.clone();
            root.accessibility.description = accessibility.description.clone();
        }
        let mut accessibility_baseline = AccessibilityInfo::default();
        accessibility_baseline.role = root.accessibility.role.clone();
        accessibility_baseline.label = root.accessibility.label.clone();
        accessibility_baseline.description = root.accessibility.description.clone();
        root.set_accessibility_baseline(accessibility_baseline);

        let css_props = render::resolve_css_props(self.component.props.as_ref(), state);
        if mode == FrontendRenderMode::Embedded {
            root.mark_component_wrapper();
            render::declare_instance_css_props(&mut root, &css_props);
        }
        let resolver = StyleResolver::new(theme).with_props(css_props);
        let rules = self
            .component
            .style
            .as_ref()
            .map(|style| style.rules.as_slice())
            .unwrap_or(&[]);

        if let Some(template) = &self.component.template {
            let root_context = style::child_style_context(
                &root.computed_style,
                StyleContext {
                    container_width: width as f32,
                    container_height: height as f32,
                },
            );
            let build_style = render::BuildStyleContext::new(rules, &resolver)
                .with_handler_namespacing(mode == FrontendRenderMode::Embedded)
                .with_projection(projection);
            let children = &mut *root.children;
            children.reserve(render::fixed_child_count(&template.root));
            for (index, node) in template.root.iter().enumerate() {
                let previous = selective.and_then(|(previous, ids)| {
                    previous.children.get(index).map(|child| (child, ids))
                });
                // Surface slots own their wrapper. Nested customizable slots
                // and projection outlets instead contribute their children
                // directly to the host.
                if matches!(node, mesh_core_component::template::TemplateNode::Slot(slot)
                    if slot.extension_point.is_some())
                {
                    children.push(render::build_widget_node_inner(
                        node,
                        &self.manifest,
                        &build_style,
                        Some(&root.computed_style),
                        root_context,
                        state,
                        instance_key,
                        composition,
                        previous,
                    ));
                } else {
                    render::append_widget_nodes(
                        children,
                        node,
                        &self.manifest,
                        &build_style,
                        Some(&root.computed_style),
                        root_context,
                        state,
                        instance_key,
                        composition,
                        previous,
                    );
                }
            }
            for child in root.children.iter_mut() {
                render::unwrap_root_popover(child);
            }
            if let Some(surface_root) = root.children.first_mut() {
                if mode == FrontendRenderMode::Surface {
                    surface_root.mark_surface_root();
                } else {
                    surface_root.clear_surface_root();
                }
            }
        }

        // Do not hand duplicate or unknown nodes to layout. Compiler template
        // validation rejects unknown source tags; this guard also covers
        // runtime composition paths that can reuse an authored subtree.
        if let Err(error) = validate_widget_tree(&root) {
            tracing::error!(
                target: "mesh::frontend::compiler",
                error = %error,
                "rejecting invalid widget tree before compiler layout"
            );
            root.children.clear();
        }

        // Embedded trees are laid out after composition, against the embedded
        // node's constraints — not the host's full bounds available here.
        if mode == FrontendRenderMode::Surface && !defer_layout {
            LayoutEngine::compute_with_measurer(&mut root, width as f32, height as f32, measurer);
        }
        mesh_core_elements::normalize_validated_accessibility_before_finalization(&mut root);
        root
    }

    pub fn referenced_component_tags(&self) -> Vec<String> {
        let mut tags = Vec::new();
        if let Some(template) = &self.component.template {
            render::collect_component_tags(&template.root, &mut tags);
        }
        tags.sort();
        tags.dedup();
        tags
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    /// Evaluates each expression in a fresh Luau context seeded with the
    /// state, standing in for the component host's evaluator in compiler tests.
    pub(crate) struct LuauExpressions<'a>(pub(crate) &'a dyn VariableStore);

    impl FrontendCompositionResolver for LuauExpressions<'_> {
        fn evaluate_template_expression(
            &self,
            _instance_key: &str,
            expression: &mesh_core_expression::CompiledExpression,
            locals: &serde_json::Map<String, serde_json::Value>,
        ) -> Option<TemplateExpressionResult> {
            let mut context = mesh_core_scripting::ScriptContext::new(
                "@test/frontend-expression",
                Default::default(),
            )
            .unwrap();
            let compiled = mesh_core_expression::compile_expression(expression.source()).unwrap();
            context
                .compile_and_execute_component_with_compiled("", &[], &[compiled])
                .unwrap();
            for name in self.0.keys() {
                if let Some(value) = self.0.get_ref(&name).cloned().or_else(|| self.0.get(&name))
                    && !value.is_null()
                {
                    context.seed_context_global(&name, value).unwrap();
                }
            }
            let (value, service_reads) = context
                .evaluate_compiled_template_expression(expression, locals)
                .ok()?;
            Some(TemplateExpressionResult {
                value,
                service_reads,
                failed: false,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core_component::template::{Attribute, AttributeValue};
    use std::collections::HashMap;

    #[test]
    fn component_specifiers_leave_out_library_requires() {
        let component = mesh_core_component::parse_component(
            r#"<template><column><Timer /><Mixer /></column></template>
<script lang="luau">
local Timer = require("@test/timer")
local Mixer = require("@test/kit/mixer")
local rules = require("@test/timer/rules")
local Unused = require("@test/kit/unused")
</script>"#,
        )
        .unwrap();
        assert_eq!(
            component_import_specifiers(&component),
            ["@test/timer", "@test/kit/mixer"]
        );
    }

    struct MapStore(HashMap<String, serde_json::Value>);

    impl mesh_core_elements::VariableStore for MapStore {
        fn get(&self, name: &str) -> Option<serde_json::Value> {
            self.0.get(name).cloned()
        }

        fn get_ref<'a>(&'a self, name: &str) -> Option<&'a serde_json::Value> {
            self.0.get(name)
        }

        fn keys(&self) -> Vec<String> {
            self.0.keys().cloned().collect()
        }
    }

    #[test]
    fn shipped_settings_surface_compiles_with_local_pages() {
        let module_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../modules/frontend/settings")
            .canonicalize()
            .unwrap();
        let loaded = mesh_core_module::manifest::load_canonical_manifest(&module_dir)
            .expect("settings manifest should load");
        let compiled = compile_frontend_module(&loaded.manifest, &module_dir)
            .expect("settings module should compile");

        for page in [
            "AdvancedPage",
            "AppearancePage",
            "KeyboardPage",
            "PrefsPage",
        ] {
            assert!(
                compiled.has_local_component(None, page),
                "settings should register {page}"
            );
        }
        assert!(compiled.has_local_component(
            Some(&module_dir.join("src/components/prefs-page.mesh")),
            "AudioPage",
        ));
        assert_eq!(compiled.watched_paths.len(), 9);
    }

    #[test]
    fn compiles_a_declared_alternate_frontend_entrypoint() {
        let module_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../modules/frontend/settings");
        let loaded = mesh_core_module::manifest::load_canonical_manifest(&module_dir)
            .expect("settings manifest should load");

        let compiled = compile_frontend_entrypoint(
            &loaded.manifest,
            &module_dir,
            "src/components/advanced-page.mesh",
        )
        .expect("an alternate frontend entrypoint should compile");

        assert!(
            compiled
                .source_path
                .ends_with("src/components/advanced-page.mesh")
        );
        assert_eq!(compiled.watched_paths, vec![compiled.source_path.clone()]);
    }

    #[test]
    fn compiled_frontend_revision_is_shared_and_content_addressed() {
        let module_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../modules/frontend/settings");
        let loaded = mesh_core_module::manifest::load_canonical_manifest(&module_dir)
            .expect("settings manifest should load");
        let revision = compile_frontend_module_revision(&loaded.manifest, &module_dir)
            .expect("settings module should compile as an immutable revision");

        assert_ne!(revision.revision(), 0);
        assert_eq!(revision.as_module().manifest.package.id, "@mesh/settings");
        assert!(std::ptr::eq(revision.as_module(), &*revision));
    }

    #[test]
    fn touch_gesture_proof_fixture_compiles_with_authoring_handlers() {
        fn gesture_pad(node: &WidgetNode) -> Option<&WidgetNode> {
            if node.attributes.get(Prop::Class).is_some_and(|classes| {
                classes
                    .split_whitespace()
                    .any(|class| class == "gesture-pad")
            }) {
                return Some(node);
            }
            node.children.iter().find_map(gesture_pad)
        }

        let module_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../modules/frontend/touch-gesture-proof");
        let loaded = mesh_core_module::manifest::load_canonical_manifest(&module_dir)
            .expect("touch gesture proof manifest should load");
        let compiled = compile_frontend_module(&loaded.manifest, &module_dir)
            .expect("touch gesture proof module should compile");
        let theme = mesh_core_theme::default_theme();
        let tree = compiled.build_preview_tree(&theme, 380, 220);
        let pad = gesture_pad(&tree).expect("gesture proof pad");

        for handler in [
            "click",
            "swipe",
            "pinch",
            "hold",
            "touchstart",
            "touchmove",
            "touchend",
            "touchcancel",
            "tap",
            "doubletap",
            "longpress",
        ] {
            assert!(
                pad.event_handlers.contains_key(handler),
                "missing {handler}"
            );
        }
    }

    #[test]
    fn normalizes_on_prefixed_event_handler_names() {
        let attrs = vec![
            Attribute {
                name: "onclick".into(),
                value: AttributeValue::EventHandler("openPanel".into()),
                quoted_expression: false,
                span: None,
            },
            Attribute {
                name: "onchange".into(),
                value: AttributeValue::EventHandler("updateValue".into()),
                quoted_expression: false,
                span: None,
            },
            Attribute {
                name: "onrelease".into(),
                value: AttributeValue::EventHandler("finishDrag".into()),
                quoted_expression: false,
                span: None,
            },
            Attribute {
                name: "onfocus".into(),
                value: AttributeValue::EventHandler("focusControl".into()),
                quoted_expression: false,
                span: None,
            },
        ];

        let (_, _, _, handlers, _) = render::parse_attributes(&attrs, None);

        assert_eq!(
            handlers.get("click").map(HandlerTarget::as_str),
            Some("openPanel")
        );
        assert_eq!(
            handlers.get("change").map(HandlerTarget::as_str),
            Some("updateValue")
        );
        assert_eq!(
            handlers.get("release").map(HandlerTarget::as_str),
            Some("finishDrag")
        );
        assert_eq!(
            handlers.get("focus").map(HandlerTarget::as_str),
            Some("focusControl")
        );
        assert!(!handlers.contains_key("onclick"));
        assert!(!handlers.contains_key("onchange"));
        assert!(!handlers.contains_key("onrelease"));
        assert!(!handlers.contains_key("onfocus"));
    }

    #[test]
    fn resolves_event_handler_props_from_state_strings() {
        let attrs = vec![Attribute {
            name: "onclick".into(),
            value: AttributeValue::EventHandler("onActivate".into()),
            quoted_expression: false,
            span: None,
        }];
        let store = MapStore(
            [(
                "onActivate".to_string(),
                serde_json::json!("__mesh_embed__::@test/root::toggleSurface"),
            )]
            .into_iter()
            .collect(),
        );

        let (_, _, _, handlers, _) = render::parse_attributes(&attrs, Some(&store));

        assert_eq!(
            handlers.get("click").map(HandlerTarget::as_str),
            Some("toggleSurface")
        );
        assert_eq!(
            handlers.get("click").and_then(HandlerTarget::instance_key),
            Some("@test/root")
        );
    }

    #[test]
    fn resolves_bound_event_handler_props_from_state_strings() {
        let attrs = vec![Attribute {
            name: "onfocus".into(),
            value: AttributeValue::Binding("onFocusProxy".into()),
            quoted_expression: false,
            span: None,
        }];
        let store = MapStore(
            [(
                "onFocusProxy".to_string(),
                serde_json::json!("__mesh_embed__::@test/root::markFocused"),
            )]
            .into_iter()
            .collect(),
        );

        let (_, _, resolved, handlers, _) = render::parse_attributes(&attrs, Some(&store));

        assert!(resolved.is_empty());
        assert_eq!(
            handlers.get("focus").map(HandlerTarget::as_str),
            Some("markFocused")
        );
        assert_eq!(
            handlers.get("focus").and_then(HandlerTarget::instance_key),
            Some("@test/root")
        );
    }

    #[test]
    fn for_node_iterates_over_list() {
        let source = r#"
<template>
  <box>
    {#for item in items}
      <text>{item.name}</text>
    {/for}
  </box>
</template>
"#;
        let module = mesh_core_component::parse_component(source).unwrap();
        let manifest = mesh_core_module::Manifest {
            package: mesh_core_module::ModuleSection {
                id: "test".into(),
                version: "0.1.0".into(),
                module_type: mesh_core_module::ModuleType::Widget,
                api_version: "0.1.0".into(),
                name: None,
                license: None,
                description: None,
                authors: vec![],
                repository: None,
            },
            compatibility: Default::default(),
            dependencies: Default::default(),
            capabilities: Default::default(),
            entrypoints: Default::default(),
            accessibility: None,
            keybinds: Default::default(),
            i18n: None,
            theme: None,
            service: None,
            provides: vec![],
            interface: None,
            interfaces: Vec::new(),
            extensions: vec![],
            exports: Default::default(),
            hosted_extension_points: Default::default(),
            extension_point_contributions: Default::default(),
            surface_layout: None,
            assets: None,
            icons: None,
            icon_pack: None,
            icon_requirements: Default::default(),
            translations: Default::default(),
        };
        let theme = mesh_core_theme::default_theme();
        let store = MapStore(
            [(
                "items".to_string(),
                serde_json::json!([{"name": "Alice"}, {"name": "Bob"}]),
            )]
            .into_iter()
            .collect(),
        );
        let compiled = CompiledFrontendModule {
            manifest,
            source_path: std::path::PathBuf::from("test.mesh"),
            component: module.into(),
            public_props: Default::default(),
            local_components: Default::default(),
            module_component_imports: Default::default(),
            watched_paths: Vec::new(),
            source_bytes: Default::default(),
        };
        let tree = compiled.build_preview_tree_with_state(
            &theme,
            400,
            300,
            &store,
            &test_support::LuauExpressions(&store),
        );
        let texts = collect_text_content(&tree);
        assert!(
            texts.contains(&"Alice".to_string()),
            "expected Alice in {texts:?}"
        );
        assert!(
            texts.contains(&"Bob".to_string()),
            "expected Bob in {texts:?}"
        );
    }

    #[test]
    fn deferred_tree_checks_each_identity_once_before_normalization() {
        let compiled = make_test_module(
            "<template><row><text>first</text><text>second</text></row></template>",
        );
        let store = MapStore(HashMap::new());
        let scope = mesh_core_elements::frame_work::Scope::new(true);
        let tree = compiled.build_tree_for_finalization(
            &mesh_core_theme::default_theme(),
            400,
            300,
            Some(&store),
            "root",
            &test_support::LuauExpressions(&store),
            None,
        );
        assert_eq!(tree.node_count(), 4);
        assert_eq!(scope.snapshot()["validation"], tree.node_count() as u64);
    }

    #[test]
    fn conditional_between_siblings_reserves_its_guaranteed_child() {
        let compiled = make_test_module(
            r#"<template><row><text>a</text>
                {#if show}<text>b</text>{:else}<text>c</text>{/if}
                <text>d</text></row></template>"#,
        );
        let store = MapStore(HashMap::from([("show".into(), false.into())]));
        let tree = compiled.build_preview_tree_with_state(
            &mesh_core_theme::default_theme(),
            400,
            300,
            &store,
            &test_support::LuauExpressions(&store),
        );
        let row = find_first_by_tag(&tree, "row").unwrap();
        assert_eq!(row.children.len(), 3);
        assert_eq!(row.children.capacity(), 3);
    }

    #[test]
    fn hidden_loop_fragments_do_not_reserve_a_widget_per_item() {
        let compiled = make_test_module(
            r#"<template><row>{#for item in items}{#if item}<text>visible</text>{/if}{/for}</row></template>"#,
        );
        let store = MapStore(HashMap::from([(
            "items".into(),
            serde_json::Value::Array(vec![serde_json::Value::Bool(false); 128]),
        )]));
        let tree = compiled.build_preview_tree_with_state(
            &mesh_core_theme::default_theme(),
            400,
            300,
            &store,
            &test_support::LuauExpressions(&store),
        );
        let row = find_first_by_tag(&tree, "row").unwrap();
        assert!(row.children.is_empty());
        assert_eq!(row.children.capacity(), 0);
    }

    #[test]
    fn loop_fragments_annotate_only_their_own_children() {
        let compiled = make_test_module(
            r#"<template><row><text>before</text>
                {#for item in items key={item.id}}
                    {#if item.visible}<text>{item.id}</text><text>extra</text>{/if}
                    <text>after item</text>
                {/for}
                <text>after</text></row></template>"#,
        );
        let store = MapStore(HashMap::from([(
            "items".into(),
            serde_json::json!([
                {"id": "a", "visible": true},
                {"id": "b", "visible": false},
                {"id": "c", "visible": true}
            ]),
        )]));
        let tree = compiled.build_preview_tree_with_state(
            &mesh_core_theme::default_theme(),
            400,
            300,
            &store,
            &test_support::LuauExpressions(&store),
        );
        let row = find_first_by_tag(&tree, "row").unwrap();
        assert_eq!(
            collect_text_content(row),
            ["before", "a", "extra", "after item", "after item", "c", "extra", "after item", "after"]
        );
        assert_eq!(row.children.len(), 9);
        assert!(row.children[0].loop_identity().is_none());
        assert!(row.children[8].loop_identity().is_none());
        let keys = row.children[1..8]
            .iter()
            .map(|child| child.loop_identity().unwrap())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(keys.len(), 7);
    }

    #[test]
    fn for_node_children_expand_into_the_parent_without_a_wrapper() {
        // {#for} is layout-transparent: its active children join the surrounding
        // list directly. A synthetic `column` wrapper used to stand in for the
        // block, inheriting author-facing column theme defaults and spacing
        // every child.
        let source = r#"
<template>
  <box>
    {#for item in items}
      <text>{item.name}</text>
    {/for}
  </box>
</template>
"#;
        let module = mesh_core_component::parse_component(source).unwrap();
        let manifest = mesh_core_module::Manifest {
            package: mesh_core_module::ModuleSection {
                id: "test".into(),
                version: "0.1.0".into(),
                module_type: mesh_core_module::ModuleType::Widget,
                api_version: "0.1.0".into(),
                name: None,
                license: None,
                description: None,
                authors: vec![],
                repository: None,
            },
            compatibility: Default::default(),
            dependencies: Default::default(),
            capabilities: Default::default(),
            entrypoints: Default::default(),
            accessibility: None,
            keybinds: Default::default(),
            i18n: None,
            theme: None,
            service: None,
            provides: vec![],
            interface: None,
            interfaces: Vec::new(),
            extensions: vec![],
            exports: Default::default(),
            hosted_extension_points: Default::default(),
            extension_point_contributions: Default::default(),
            surface_layout: None,
            assets: None,
            icons: None,
            icon_pack: None,
            icon_requirements: Default::default(),
            translations: Default::default(),
        };
        let theme = mesh_core_theme::default_theme();
        let store = MapStore(
            [("items".to_string(), serde_json::json!([{"name": "Alice"}]))]
                .into_iter()
                .collect(),
        );
        let compiled = CompiledFrontendModule {
            manifest,
            source_path: std::path::PathBuf::from("test.mesh"),
            component: module.into(),
            public_props: Default::default(),
            local_components: Default::default(),
            module_component_imports: Default::default(),
            watched_paths: Vec::new(),
            source_bytes: Default::default(),
        };
        let tree = compiled.build_preview_tree_with_state(
            &theme,
            400,
            300,
            &store,
            &test_support::LuauExpressions(&store),
        );
        fn find_tag<'a>(node: &'a WidgetNode, tag: &str) -> Option<&'a WidgetNode> {
            if node.tag == tag {
                return Some(node);
            }
            node.children.iter().find_map(|child| find_tag(child, tag))
        }
        assert!(
            find_tag(&tree, "column").is_none(),
            "{{#for}} must not introduce a synthetic wrapper node"
        );
        let parent = find_tag(&tree, "box").expect("authored box node");
        assert!(
            parent.children.iter().all(|child| child.tag == "text"),
            "loop bodies must be direct children of the authored parent, found {:?}",
            parent
                .children
                .iter()
                .map(|child| child.tag.as_str())
                .collect::<Vec<_>>()
        );
        assert_eq!(collect_text_content(parent), vec!["Alice".to_string()]);
    }

    struct WindowedStore {
        items: MapStore,
        window: Option<(usize, usize)>,
        automatic: bool,
    }

    impl mesh_core_elements::VariableStore for WindowedStore {
        fn get(&self, name: &str) -> Option<serde_json::Value> {
            self.items.get(name)
        }

        fn get_ref<'a>(&'a self, name: &str) -> Option<&'a serde_json::Value> {
            self.items.get_ref(name)
        }

        fn keys(&self) -> Vec<String> {
            self.items.keys()
        }

        fn virtual_window(&self, _list_id: &str) -> Option<mesh_core_elements::VirtualRange> {
            self.window.map(|(first, last)| mesh_core_elements::VirtualRange {
                first,
                last,
                extent: if last == usize::MAX { 0.0 } else { 40.0 },
                spacers: None,
                columns: 1,
            })
        }

        fn supports_virtual_windows(&self) -> bool {
            self.automatic
        }
    }

    /// Builds `<box style="flex-direction: ...">{#for ...}<text/>{/for}</box>`
    /// over `count` items and returns the box's children.
    fn windowed_children(
        header: &str,
        direction: &str,
        count: usize,
        window: Option<(usize, usize)>,
    ) -> Vec<WidgetNode> {
        windowed_children_with(header, direction, count, window, false)
    }

    fn windowed_children_with(
        header: &str,
        direction: &str,
        count: usize,
        window: Option<(usize, usize)>,
        automatic: bool,
    ) -> Vec<WidgetNode> {
        let source = format!(
            r#"<template><box style="flex-direction: {direction}">{{#for item in items {header}}}<text>{{item}}</text>{{/for}}</box></template>"#
        );
        let component = mesh_core_component::parse_component(&source).unwrap();
        let manifest = mesh_core_module::Manifest {
            package: mesh_core_module::ModuleSection {
                id: "test".into(),
                version: "0.1.0".into(),
                module_type: mesh_core_module::ModuleType::Widget,
                api_version: "0.1.0".into(),
                name: None,
                license: None,
                description: None,
                authors: vec![],
                repository: None,
            },
            compatibility: Default::default(),
            dependencies: Default::default(),
            capabilities: Default::default(),
            entrypoints: Default::default(),
            accessibility: None,
            keybinds: Default::default(),
            i18n: None,
            theme: None,
            service: None,
            provides: vec![],
            interface: None,
            interfaces: Vec::new(),
            extensions: vec![],
            exports: Default::default(),
            hosted_extension_points: Default::default(),
            extension_point_contributions: Default::default(),
            surface_layout: None,
            assets: None,
            icons: None,
            icon_pack: None,
            icon_requirements: Default::default(),
            translations: Default::default(),
        };
        let items: Vec<_> = (0..count).map(|index| serde_json::json!(index)).collect();
        let store = WindowedStore {
            items: MapStore(
                [("items".to_string(), serde_json::Value::Array(items))]
                    .into_iter()
                    .collect(),
            ),
            window,
            automatic,
        };
        let compiled = CompiledFrontendModule {
            manifest,
            source_path: std::path::PathBuf::from("test.mesh"),
            component: component.into(),
            public_props: Default::default(),
            local_components: Default::default(),
            module_component_imports: Default::default(),
            watched_paths: Vec::new(),
            source_bytes: Default::default(),
        };
        let theme = mesh_core_theme::default_theme();
        let tree = compiled.build_preview_tree_with_state(
            &theme,
            400,
            300,
            &store,
            &test_support::LuauExpressions(&store),
        );
        fn find_box(node: &WidgetNode) -> Option<&WidgetNode> {
            if node.tag == "box" {
                return Some(node);
            }
            node.children.iter().find_map(find_box)
        }
        find_box(&tree).expect("authored box").children.to_vec()
    }

    fn spacer_style(node: &WidgetNode) -> Option<&str> {
        node.attributes
            .get(mesh_core_elements::Prop::DataMeshVirtualList)
            .map(|_| node.attributes.get(mesh_core_elements::Prop::Style).unwrap().as_str())
    }

    #[test]
    fn windowed_for_builds_only_the_chosen_range_with_exact_spacers() {
        let children = windowed_children("window=40 overscan=2", "column", 100, Some((10, 15)));
        assert_eq!(children.len(), 7);
        assert_eq!(spacer_style(&children[0]), Some("height: 400px; flex-shrink: 0"));
        assert!(children[1..6].iter().all(|child| child.tag == "text"));
        assert_eq!(spacer_style(&children[6]), Some("height: 3400px; flex-shrink: 0"));
        let leading = children[0]
            .attributes
            .get(mesh_core_elements::Prop::DataMeshVirtualList)
            .unwrap();
        assert!(leading.ends_with(" 10 15 100 40 2 0 1"), "{leading}");
        assert_eq!(
            children[0].computed_style.height,
            mesh_core_elements::style::Dimension::Px(400.0)
        );
        assert_eq!(children[0].computed_style.flex_shrink, 0.0);
    }

    #[test]
    fn windowed_for_without_a_chosen_range_builds_the_initial_window() {
        let children = windowed_children("window=40 overscan=2", "column", 100, None);
        // 24 initial items plus overscan, then one trailing spacer.
        assert_eq!(children.len(), 26 + 1);
        assert_eq!(spacer_style(&children[26]), Some("height: 2960px; flex-shrink: 0"));
        assert!(spacer_style(&children[0]).is_none());
    }

    #[test]
    fn windowed_for_sizes_spacers_along_the_row_axis() {
        let children = windowed_children("window=64", "row", 50, Some((20, 30)));
        assert_eq!(spacer_style(&children[0]), Some("width: 1280px; flex-shrink: 0"));
        assert_eq!(
            children[0].computed_style.width,
            mesh_core_elements::style::Dimension::Px(1280.0)
        );
    }

    #[test]
    fn windowed_for_clamps_the_chosen_range_and_adds_no_spacer_when_whole() {
        let children = windowed_children("window=40", "column", 6, Some((0, 500)));
        assert_eq!(children.len(), 6);
        assert!(children.iter().all(|child| child.tag == "text"));
        let children = windowed_children("window=40", "column", 6, Some((400, 500)));
        assert_eq!(children.len(), 1);
        assert_eq!(spacer_style(&children[0]), Some("height: 240px; flex-shrink: 0"));
    }

    #[test]
    fn large_unannotated_for_is_windowed_when_the_host_drives_windows() {
        let children = windowed_children_with("", "column", 500, None, true);
        // 24 initial items plus the default overscan, then a trailing spacer
        // that is empty until the host has measured an item.
        assert_eq!(children.len(), 27 + 1);
        assert_eq!(spacer_style(&children[27]), Some("height: 0px; flex-shrink: 0"));
        assert!(
            children[27]
                .attributes
                .get(mesh_core_elements::Prop::DataMeshVirtualList)
                .unwrap()
                .ends_with(" 0 27 500 0 3 1 1")
        );
    }

    #[test]
    fn measured_automatic_window_sizes_spacers_from_the_measured_extent() {
        let children = windowed_children_with("", "column", 500, Some((10, 20)), true);
        assert_eq!(children.len(), 10 + 2);
        assert_eq!(spacer_style(&children[0]), Some("height: 400px; flex-shrink: 0"));
        assert_eq!(spacer_style(&children[11]), Some("height: 19200px; flex-shrink: 0"));
    }

    #[test]
    fn unannotated_for_is_not_windowed_without_a_driving_host_or_below_the_minimum() {
        assert_eq!(windowed_children_with("", "column", 500, None, false).len(), 500);
        assert_eq!(windowed_children_with("", "column", 99, None, true).len(), 99);
    }

    #[test]
    fn a_full_range_builds_every_item_without_spacers() {
        let full = Some((0, usize::MAX));
        let children = windowed_children_with("", "column", 500, full, true);
        assert_eq!(children.len(), 500);
        assert!(children.iter().all(|child| child.tag == "text"));
        let declared = windowed_children_with("window=40", "column", 500, full, true);
        assert_eq!(declared.len(), 500);
    }

    #[test]
    fn spacers_account_for_the_parent_gap() {
        // 40px items 10px apart: ten skipped items span 10 * 50 - 10 (the gap
        // layout already adds beside the spacer).
        let children =
            windowed_children("window=40", "column; gap: 10px", 100, Some((10, 15)));
        assert_eq!(spacer_style(&children[0]), Some("height: 490px; flex-shrink: 0"));
        assert_eq!(spacer_style(&children[6]), Some("height: 4240px; flex-shrink: 0"));
    }

    #[test]
    fn windowed_items_keep_their_identity_and_report_their_place_in_the_set() {
        use mesh_core_elements::Prop;
        let item = |children: &[WidgetNode], ordinal: &str| -> WidgetNode {
            children
                .iter()
                .find(|child| {
                    child.attributes.get(Prop::Content).map(String::as_str) == Some(ordinal)
                })
                .unwrap_or_else(|| panic!("item {ordinal} not built"))
                .clone()
        };
        let early = windowed_children("window=40", "column", 100, Some((10, 15)));
        let late = windowed_children("window=40", "column", 100, Some((12, 18)));
        let (a, b) = (item(&early, "12"), item(&late, "12"));
        assert!(a.loop_identity().is_some());
        assert_eq!(a.loop_identity(), b.loop_identity());
        assert_ne!(
            a.loop_identity(),
            item(&early, "13").loop_identity(),
            "neighbouring items are distinct"
        );
        assert_eq!(a.attributes.get(Prop::AriaPosinset).map(String::as_str), Some("13"));
        assert_eq!(a.attributes.get(Prop::AriaSetsize).map(String::as_str), Some("100"));

        let spacers: Vec<_> = early
            .iter()
            .filter(|child| child.attributes.get(Prop::DataMeshVirtualList).is_some())
            .collect();
        assert_eq!(spacers.len(), 2);
        assert!(spacers.iter().all(|spacer| {
            spacer.attributes.get(Prop::AriaHidden).map(String::as_str) == Some("true")
                && spacer.loop_identity().is_some()
        }));
        assert_ne!(spacers[0].loop_identity(), spacers[1].loop_identity());
    }

    #[test]
    fn unwindowed_for_ignores_a_host_window() {
        let children = windowed_children("", "column", 30, Some((5, 8)));
        assert_eq!(children.len(), 30);
    }

    #[test]
    fn for_node_borrows_iterable_without_owned_root_clone() {
        use std::cell::Cell;

        struct CountingStore {
            values: HashMap<String, serde_json::Value>,
            owned_gets: Cell<usize>,
        }

        impl mesh_core_elements::VariableStore for CountingStore {
            fn get(&self, name: &str) -> Option<serde_json::Value> {
                if name == "items" {
                    self.owned_gets.set(self.owned_gets.get() + 1);
                }
                self.values.get(name).cloned()
            }

            fn get_ref<'a>(&'a self, name: &str) -> Option<&'a serde_json::Value> {
                self.values.get(name)
            }

            fn keys(&self) -> Vec<String> {
                self.values.keys().cloned().collect()
            }
        }

        let source = r#"
<template>
  <box>
    {#for item in items}
      <text>{item.name}</text>
    {/for}
  </box>
</template>
"#;
        let compiled = make_test_module(source);
        let theme = mesh_core_theme::default_theme();
        let items = (0..256)
            .map(|index| serde_json::json!({ "name": format!("Item {index}") }))
            .collect::<Vec<_>>();
        let store = CountingStore {
            values: [("items".to_string(), serde_json::Value::Array(items))]
                .into_iter()
                .collect(),
            owned_gets: Cell::new(0),
        };

        let tree = compiled.build_preview_tree_with_state(
            &theme,
            400,
            300,
            &store,
            &test_support::LuauExpressions(&store),
        );
        let texts = collect_text_content(&tree);
        assert!(texts.contains(&"Item 255".to_string()));
        assert_eq!(
            store.owned_gets.get(),
            0,
            "loop iteration should borrow the iterable instead of cloning the root array"
        );
    }

    #[test]
    fn for_node_falls_back_to_owned_iterable_store() {
        struct OwnedOnlyStore(HashMap<String, serde_json::Value>);

        impl mesh_core_elements::VariableStore for OwnedOnlyStore {
            fn get(&self, name: &str) -> Option<serde_json::Value> {
                self.0.get(name).cloned()
            }

            fn keys(&self) -> Vec<String> {
                self.0.keys().cloned().collect()
            }
        }

        let source = r#"
<template>
  <box>
    {#for item in items}
      <text>{item.name}</text>
    {/for}
  </box>
</template>
"#;
        let compiled = make_test_module(source);
        let theme = mesh_core_theme::default_theme();
        let store = OwnedOnlyStore(
            [(
                "items".to_string(),
                serde_json::json!([{"name": "Fallback"}]),
            )]
            .into_iter()
            .collect(),
        );

        let tree = compiled.build_preview_tree_with_state(
            &theme,
            400,
            300,
            &store,
            &test_support::LuauExpressions(&store),
        );
        let texts = collect_text_content(&tree);
        assert!(
            texts.contains(&"Fallback".to_string()),
            "owned-only stores should continue to render loop items"
        );
    }

    #[test]
    fn embedded_build_defers_layout_until_surface_composition() {
        let compiled = make_test_module(
            r#"
<template>
  <column>
    <text onclick="onFirst">first</text>
    <text>second</text>
  </column>
</template>
"#,
        );
        let theme = mesh_core_theme::default_theme();

        let embedded = compiled.build_tree_with_state(
            &theme,
            400,
            300,
            None,
            FrontendRenderMode::Embedded,
            "test/embedded",
            None,
            None,
        );
        let surface = compiled.build_tree_with_state(
            &theme,
            400,
            300,
            None,
            FrontendRenderMode::Surface,
            "test/surface",
            None,
            None,
        );

        assert_eq!(embedded.layout.width, 0.0);
        assert_eq!(embedded.layout.height, 0.0);
        assert_eq!(
            embedded.computed_style.direction,
            mesh_core_elements::style::FlexDirection::Column
        );
        assert_eq!(
            embedded.computed_style.align_self,
            mesh_core_elements::style::AlignSelf::Stretch
        );
        assert_eq!(
            embedded.computed_style.justify_content,
            mesh_core_elements::style::JustifyContent::Center
        );
        assert_eq!(
            embedded.children[0].children[0]
                .event_handlers
                .get("click")
                .map(HandlerTarget::as_str),
            Some("onFirst")
        );
        assert_eq!(
            embedded.children[0].children[0]
                .event_handlers
                .get("click")
                .and_then(HandlerTarget::instance_key),
            Some("test/embedded")
        );
        assert!(surface.layout.width > 0.0);
        assert!(surface.layout.height > 0.0);
    }

    #[test]
    fn surface_roots_inherit_the_active_ui_font_family() {
        let compiled = make_test_module("<template><text>font test</text></template>");
        let mut theme = mesh_core_theme::default_theme();
        theme.set_token(
            "typography.family",
            mesh_core_theme::TokenValue::String("DejaVu Serif".into()),
            mesh_core_theme::ThemeProvenance::UserOverride,
        );

        let surface = compiled.build_preview_tree(&theme, 400, 300);
        let embedded = compiled.build_tree_with_state(
            &theme,
            400,
            300,
            None,
            FrontendRenderMode::Embedded,
            "test/embedded-font",
            None,
            None,
        );

        for tree in [&surface, &embedded] {
            assert_eq!(tree.computed_style.font_family.as_ref(), "DejaVu Serif");
            assert_eq!(
                tree.children[0].computed_style.font_family.as_ref(),
                "DejaVu Serif"
            );
        }
    }

    #[test]
    fn shipped_navigation_surface_root_spans_available_width() {
        fn first_node_with_class<'a>(
            node: &'a WidgetNode,
            class_name: &str,
        ) -> Option<&'a WidgetNode> {
            if node
                .attributes
                .get(Prop::Class)
                .is_some_and(|classes| classes.split_whitespace().any(|class| class == class_name))
            {
                return Some(node);
            }
            node.children
                .iter()
                .find_map(|child| first_node_with_class(child, class_name))
        }

        let module_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../modules/frontend/navigation-bar");
        let loaded = mesh_core_module::manifest::load_canonical_manifest(&module_dir)
            .expect("navigation manifest should load");
        let compiled = compile_frontend_module(&loaded.manifest, &module_dir)
            .expect("navigation module should compile");
        let theme = mesh_core_theme::default_theme();
        let state = MapStore(HashMap::from([(
            "props".to_string(),
            serde_json::json!({ "blur_enabled": true }),
        )]));
        let tree = compiled.build_preview_tree_with_state(
            &theme,
            960,
            40,
            &state,
            &test_support::LuauExpressions(&state),
        );
        let nav_shell = first_node_with_class(&tree, "nav-shell").expect("nav-shell node");

        assert_eq!(tree.layout.width.round() as u32, 960);
        assert_eq!(tree.layout.height.round() as u32, 40);
        assert_eq!(
            nav_shell.layout.width.round() as u32,
            960,
            "nav-shell should span the surface width, got {:?}",
            nav_shell.layout
        );
        assert_eq!(
            nav_shell.layout.x.round() as u32,
            0,
            "surface margin must not shift the pixels inside the buffer",
        );
        assert_eq!(
            nav_shell.layout.y.round() as u32,
            0,
            "surface margin must be lowered to compositor placement",
        );
        assert_eq!(
            nav_shell.layout.height.round() as u32,
            40,
            "nav-shell should span the bar height, got {:?}",
            nav_shell.layout
        );

        // Control size is derived, not restated: the cluster row takes the bar
        // height minus its block padding, and each control takes the row.
        let cluster = first_node_with_class(&tree, "right-cluster").expect("right-cluster node");
        assert_eq!(
            cluster.layout.height.round() as u32,
            28,
            "control row should derive from bar height minus block padding, got {:?}",
            cluster.layout
        );

        // The center region must be the middle of the bar whatever the side
        // clusters measure, so the clock cannot drift with their content.
        let center = first_node_with_class(&tree, "center-cluster").expect("center-cluster node");
        assert_eq!(
            (center.layout.x + center.layout.width / 2.0).round() as u32,
            480,
            "center cluster should be centred in the 960px bar, got {:?}",
            center.layout
        );
    }

    fn collect_text_content(node: &mesh_core_elements::WidgetNode) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(c) = node.attributes.get(Prop::Content) {
            if !c.is_empty() {
                out.push(c.clone());
            }
        }
        for child in &node.children {
            out.extend(collect_text_content(child));
        }
        out
    }

    fn find_first_by_tag<'a>(
        node: &'a mesh_core_elements::WidgetNode,
        tag: &str,
    ) -> Option<&'a mesh_core_elements::WidgetNode> {
        if node.tag == tag {
            return Some(node);
        }
        for child in &node.children {
            if let Some(found) = find_first_by_tag(child, tag) {
                return Some(found);
            }
        }
        None
    }

    #[test]
    fn component_css_fully_overrides_theme_primitive_defaults() {
        let compiled = make_test_module(
            r#"
<template>
  <row class="restyled-row">
    <button class="flat-button">Plain</button>
    <icon class="restyled-icon" name="test" />
  </row>
</template>
<style>
  .restyled-row {
    flex-direction: column;
    width: auto;
    height: auto;
    padding: 0;
    gap: 0;
  }
  .flat-button {
    padding: 0;
    gap: 0;
    border-radius: 0;
    background: transparent;
  }
  .restyled-icon {
    width: 31px;
    height: 29px;
    padding: 7px;
    border-radius: 9px;
    background: #123456;
  }
</style>
"#,
        );
        let theme = mesh_core_theme::default_theme();
        let tree = compiled.build_preview_tree(&theme, 400, 300);

        let row = find_first_by_tag(&tree, "row").expect("row");
        assert_eq!(
            row.computed_style.direction,
            mesh_core_elements::FlexDirection::Column
        );
        assert_eq!(
            row.computed_style.width,
            mesh_core_elements::Dimension::Auto
        );
        assert_eq!(
            row.computed_style.height,
            mesh_core_elements::Dimension::Auto
        );
        assert_eq!(
            row.computed_style.padding,
            mesh_core_elements::Edges::zero()
        );
        assert_eq!(row.computed_style.gap, 0.0);

        let button = find_first_by_tag(&tree, "button").expect("button");
        assert_eq!(
            button.computed_style.padding,
            mesh_core_elements::Edges::zero()
        );
        assert_eq!(button.computed_style.gap, 0.0);
        assert_eq!(
            button.computed_style.border_radius,
            mesh_core_elements::Corners::zero()
        );
        assert_eq!(
            button.computed_style.background_color,
            mesh_core_elements::Color::TRANSPARENT
        );

        let icon = find_first_by_tag(&tree, "icon").expect("icon");
        assert_eq!(
            icon.computed_style.width,
            mesh_core_elements::Dimension::Px(31.0)
        );
        assert_eq!(
            icon.computed_style.height,
            mesh_core_elements::Dimension::Px(29.0)
        );
        assert_eq!(
            icon.computed_style.padding,
            mesh_core_elements::Edges::all(7.0)
        );
        assert_eq!(
            icon.computed_style.border_radius,
            mesh_core_elements::Corners::all(9.0)
        );
        assert_eq!(
            icon.computed_style.background_color,
            mesh_core_elements::Color::from_hex("#123456").expect("color")
        );
    }

    fn make_test_module(source: &str) -> CompiledFrontendModule {
        let component = mesh_core_component::parse_component(source).unwrap();
        let manifest = mesh_core_module::Manifest {
            package: mesh_core_module::ModuleSection {
                id: "test".into(),
                version: "0.1.0".into(),
                module_type: mesh_core_module::ModuleType::Widget,
                api_version: "0.1.0".into(),
                name: None,
                license: None,
                description: None,
                authors: vec![],
                repository: None,
            },
            compatibility: Default::default(),
            dependencies: Default::default(),
            capabilities: Default::default(),
            entrypoints: Default::default(),
            accessibility: None,
            keybinds: Default::default(),
            i18n: None,
            theme: None,
            service: None,
            provides: vec![],
            interface: None,
            interfaces: Vec::new(),
            extensions: vec![],
            exports: Default::default(),
            hosted_extension_points: Default::default(),
            extension_point_contributions: Default::default(),
            surface_layout: None,
            assets: None,
            icons: None,
            icon_pack: None,
            icon_requirements: Default::default(),
            translations: Default::default(),
        };
        CompiledFrontendModule {
            manifest,
            source_path: std::path::PathBuf::from("test.mesh"),
            component: component.into(),
            public_props: Default::default(),
            local_components: Default::default(),
            module_component_imports: Default::default(),
            watched_paths: Vec::new(),
            source_bytes: Default::default(),
        }
    }

    #[test]
    fn local_component_lookup_rejects_ambiguous_owner_alias_records() {
        let mut compiled = make_test_module("<template><box /></template>");
        let owner = std::path::PathBuf::from("/module/src/owner.mesh");
        let other_owner = std::path::PathBuf::from("/module/src/other.mesh");
        compiled.source_path = owner.clone();

        let first =
            mesh_core_component::parse_component("<template><text>A</text></template>").unwrap();
        let second =
            mesh_core_component::parse_component("<template><text>B</text></template>").unwrap();
        let other =
            mesh_core_component::parse_component("<template><text>C</text></template>").unwrap();
        compiled.local_components.insert(
            scoped_local_component_key(&owner, "Item", std::path::Path::new("/module/src/a.mesh")),
            first.into(),
        );
        compiled.local_components.insert(
            scoped_local_component_key(&owner, "Item", std::path::Path::new("/module/src/b.mesh")),
            second.into(),
        );
        compiled.local_components.insert(
            scoped_local_component_key(
                &other_owner,
                "Item",
                std::path::Path::new("/module/src/c.mesh"),
            ),
            other.into(),
        );

        assert!(
            compiled.local_component_for(Some(&owner), "Item").is_none(),
            "an ambiguous owner/alias record must not select a HashMap entry"
        );
        let resolved = compiled
            .local_component_for(Some(&other_owner), "Item")
            .expect("a distinct owner may reuse the alias");
        assert_eq!(
            resolved.source_path,
            std::path::Path::new("/module/src/c.mesh")
        );
    }

    /// Computed styles must differ across a declared breakpoint.
    #[test]
    fn container_query_applies_different_styles_at_different_root_sizes() {
        let source = r#"
<style>
box {
  background-color: #111111;
  width: 100px;
}
@container (min-width: 500px) {
  box {
    background-color: #eeeeee;
    width: 200px;
  }
}
</style>
<template>
  <box />
</template>
"#;
        let compiled = make_test_module(source);
        let theme = mesh_core_theme::default_theme();

        let narrow = compiled.build_preview_tree(&theme, 400, 300);
        let narrow_box = find_first_by_tag(&narrow, "box").expect("box node");
        assert_eq!(
            narrow_box.computed_style.background_color,
            mesh_core_elements::Color::from_hex("#111111").unwrap(),
            "narrow: container query should not apply"
        );

        let wide = compiled.build_preview_tree(&theme, 600, 300);
        let wide_box = find_first_by_tag(&wide, "box").expect("box node");
        assert_eq!(
            wide_box.computed_style.background_color,
            mesh_core_elements::Color::from_hex("#eeeeee").unwrap(),
            "wide: container query should apply"
        );
    }

    /// max-width queries match at small sizes and stop past the threshold.
    #[test]
    fn container_query_max_width_inverts_across_breakpoint() {
        let source = r#"
<style>
box {
  background-color: #333333;
}
@container (max-width: 319px) {
  box {
    background-color: #aaaaaa;
  }
}
</style>
<template>
  <box />
</template>
"#;
        let compiled = make_test_module(source);
        let theme = mesh_core_theme::default_theme();

        let narrow = compiled.build_preview_tree(&theme, 300, 200);
        let narrow_box = find_first_by_tag(&narrow, "box").expect("box node");
        assert_eq!(
            narrow_box.computed_style.background_color,
            mesh_core_elements::Color::from_hex("#aaaaaa").unwrap(),
            "narrow: max-width query should match"
        );

        let wide = compiled.build_preview_tree(&theme, 400, 200);
        let wide_box = find_first_by_tag(&wide, "box").expect("box node");
        assert_eq!(
            wide_box.computed_style.background_color,
            mesh_core_elements::Color::from_hex("#333333").unwrap(),
            "wide: max-width query should not match"
        );
    }

    /// No shared computed-style state may bleed between builds.
    #[test]
    fn container_query_consecutive_builds_are_independent() {
        let source = r#"
<style>
box { background-color: #000000; }
@container (min-width: 400px) {
  box { background-color: #ffffff; }
}
</style>
<template><box /></template>
"#;
        let compiled = make_test_module(source);
        let theme = mesh_core_theme::default_theme();

        let wide = compiled.build_preview_tree(&theme, 500, 200);
        let narrow = compiled.build_preview_tree(&theme, 300, 200);

        let wide_bg = find_first_by_tag(&wide, "box")
            .unwrap()
            .computed_style
            .background_color;
        let narrow_bg = find_first_by_tag(&narrow, "box")
            .unwrap()
            .computed_style
            .background_color;

        assert_ne!(
            wide_bg, narrow_bg,
            "builds at different sizes must produce different styles"
        );
        assert_eq!(
            wide_bg,
            mesh_core_elements::Color::from_hex("#ffffff").unwrap()
        );
        assert_eq!(
            narrow_bg,
            mesh_core_elements::Color::from_hex("#000000").unwrap()
        );
    }

    #[test]
    fn shipped_glass_modules_compile() {
        let frontend = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../modules/frontend");
        let mut compiled = Vec::new();
        for entry in std::fs::read_dir(&frontend).expect("modules/frontend is readable") {
            let module_dir = entry.unwrap().path();
            let name = module_dir
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if !name.starts_with("glass-") {
                continue;
            }
            let loaded = mesh_core_module::manifest::load_canonical_manifest(&module_dir)
                .unwrap_or_else(|error| panic!("{name} manifest should load: {error}"));
            compile_frontend_module(&loaded.manifest, &module_dir)
                .unwrap_or_else(|error| panic!("{name} should compile: {error}"));
            compiled.push(name);
        }
        assert!(compiled.len() >= 4, "found {compiled:?}");
    }
}
