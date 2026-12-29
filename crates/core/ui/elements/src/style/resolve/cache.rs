use super::index::*;
use crate::Prop;
use crate::lru::LruCache;
use crate::style::*;
use mesh_core_component::style::StyleValue;
use mesh_core_theme::{ThemeTokenError, TokenValue};
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

pub(super) fn empty_variables() -> &'static StyleVariables {
    pub(super) static EMPTY: OnceLock<StyleVariables> = OnceLock::new();
    EMPTY.get_or_init(StyleVariables::default)
}

/// Where declaration application writes custom properties and reads them
/// back for `var()` resolution.
pub(super) trait VariableSink {
    fn variables(&self) -> &StyleVariables;
    fn insert_variable(&mut self, name: &str, value: &StyleValue);
}

impl VariableSink for StyleVariables {
    fn variables(&self) -> &StyleVariables {
        self
    }

    fn insert_variable(&mut self, name: &str, value: &StyleValue) {
        self.insert(name.to_owned(), value.clone());
    }
}

/// A node's custom properties during its cascade: the inherited shared map
/// until a declaration changes an entry, then a private copy. Most nodes
/// declare no variables and finish with their parent's map unchanged.
pub(super) struct VariableScope {
    base: CustomProperties,
    owned: Option<StyleVariables>,
}

impl VariableScope {
    pub(super) fn new(base: CustomProperties) -> Self {
        Self { base, owned: None }
    }

    /// Whether every insertion so far matched the inherited map.
    pub(super) fn is_unchanged(&self) -> bool {
        self.owned.is_none()
    }

    pub(super) fn finish(self) -> CustomProperties {
        match self.owned {
            Some(owned) => CustomProperties::new(owned),
            None => self.base,
        }
    }
}

impl VariableSink for VariableScope {
    fn variables(&self) -> &StyleVariables {
        self.owned.as_ref().unwrap_or(&self.base)
    }

    fn insert_variable(&mut self, name: &str, value: &StyleValue) {
        if self.variables().get(name) == Some(value) {
            return;
        }
        self.owned
            .get_or_insert_with(|| (*self.base).clone())
            .insert(name.to_owned(), value.clone());
    }
}

thread_local! {
    static AMBIENT_CONTEXT: std::cell::Cell<mesh_core_theme::ContextSetId> =
        const { std::cell::Cell::new(mesh_core_theme::ContextSetId::DEFAULT) };
}

/// The context set a node resolved without a parent style takes: the set of
/// the surface root a tree is being built for.
pub fn ambient_context() -> mesh_core_theme::ContextSetId {
    AMBIENT_CONTEXT.with(std::cell::Cell::get)
}

/// Sets [`ambient_context`] for a tree build and restores the previous set
/// when dropped.
pub struct AmbientContextGuard(mesh_core_theme::ContextSetId);

impl AmbientContextGuard {
    pub fn enter(context: mesh_core_theme::ContextSetId) -> Self {
        Self(AMBIENT_CONTEXT.with(|ambient| ambient.replace(context)))
    }
}

impl Drop for AmbientContextGuard {
    fn drop(&mut self) {
        AMBIENT_CONTEXT.with(|ambient| ambient.set(self.0));
    }
}

type ContextTokenOverrides = Arc<[(String, StyleValue)]>;
type ContextTokenCacheKey = (
    u64,
    mesh_core_theme::ContextSetId,
    Option<mesh_core_component::style::ModuleScope>,
);

thread_local! {
    static CONTEXT_TOKEN_OVERRIDES: RefCell<LruCache<ContextTokenCacheKey, ContextTokenOverrides>> =
        RefCell::new(LruCache::new(MAX_CONTEXT_TOKEN_OVERRIDE_ENTRIES));
}

const MAX_CONTEXT_TOKEN_OVERRIDE_ENTRIES: usize = 128;

/// The custom properties a node with context set `set` and `module_scope`
/// defines so global and `@module` `@context` token layers apply to it: empty
/// unless the theme has layers whose outcome under `(set, module_scope)`
/// differs from the surface-root fold.
pub(super) fn context_token_overrides(
    theme: &mesh_core_theme::Theme,
    set: mesh_core_theme::ContextSetId,
    module_scope: Option<&mesh_core_component::style::ModuleScope>,
    module_id: Option<&str>,
) -> ContextTokenOverrides {
    let scope = module_scope
        .cloned()
        .or_else(|| module_id.map(mesh_core_component::style::ModuleScope::intern));
    let key = (theme.revision(), set, scope);
    CONTEXT_TOKEN_OVERRIDES.with(|cache| {
        if let Some(overrides) = cache.borrow_mut().get(&key) {
            return overrides.clone();
        }
        let scope_name = key
            .2
            .as_ref()
            .map(mesh_core_component::style::ModuleScope::as_str);
        let overrides: ContextTokenOverrides = theme
            .context_token_overrides_for_module(set, scope_name)
            .into_iter()
            .map(|(name, value)| (name, StyleValue::Literal(value)))
            .collect();
        cache.borrow_mut().insert(key, overrides.clone());
        overrides
    })
}

thread_local! {
    pub(super) static CANDIDATE_RULE_SCRATCH: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    pub(super) static MATCHED_RULE_SCRATCH: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    pub(super) static INLINE_STYLE_CACHE: RefCell<LruCache<Arc<str>, CachedInlineStyle>> =
        RefCell::new(LruCache::new(MAX_INLINE_STYLE_CACHE_ENTRIES));
    pub(super) static SHARED_THEME_VALUE_CACHE: RefCell<LruCache<u64, LruCache<Arc<str>, CachedThemeTokenValue>>> =
        RefCell::new(LruCache::new(MAX_SHARED_THEME_REVISIONS));
    pub(super) static SHARED_THEME_DEFAULT_CACHE: RefCell<LruCache<u64, SharedThemeDefaultCache>> =
        RefCell::new(LruCache::new(MAX_SHARED_THEME_REVISIONS));
    pub(super) static THEME_DEFAULT_DECLARATION_CACHE: RefCell<LruCache<(u64, usize), CachedThemeDefaultDeclarations>> =
        RefCell::new(LruCache::new(MAX_THEME_DEFAULT_DECLARATION_CACHE_ENTRIES));
}

pub(super) const MAX_INLINE_STYLE_CACHE_ENTRIES: usize = 256;
pub(super) const MAX_SHARED_THEME_REVISIONS: usize = 16;
pub(super) const MAX_SHARED_THEME_VALUES: usize = 512;
pub(super) const MAX_SHARED_THEME_DEFAULTS_PER_REVISION: usize = 256;
pub(super) const MAX_THEME_DEFAULT_DECLARATION_CACHE_ENTRIES: usize = 512;

/// The CSS-inherited fields from a parent node. Used instead of cloning
/// the full `ComputedStyle` (~60 fields) when passing parent context into
/// recursive restyle calls.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ParentInheritedStyle {
    pub(super) custom_properties: CustomProperties,
    pub(super) context: mesh_core_theme::ContextSetId,
    pub(super) ancestry: SelectorAncestry,
    pub(super) color: Color,
    pub(super) font_family: Arc<str>,
    pub(super) font_size: f32,
    pub(super) font_weight: u16,
    pub(super) line_height: f32,
    pub(super) font_style: FontStyle,
    pub(super) letter_spacing: f32,
    pub(super) text_align: TextAlign,
    pub(super) text_direction: TextDirection,
    pub(super) text_shadows: Arc<[TextShadow]>,
    pub(super) text_transform: TextTransform,
    pub(super) font_feature_settings: Arc<str>,
    pub(super) font_size_adjust: Option<f32>,
}

impl From<&ComputedStyle> for ParentInheritedStyle {
    fn from(s: &ComputedStyle) -> Self {
        Self {
            custom_properties: s.custom_properties.clone(),
            context: s.context,
            ancestry: s.child_ancestry,
            color: s.color,
            font_family: s.font_family.clone(),
            font_size: s.font_size,
            font_weight: s.font_weight,
            line_height: s.line_height,
            font_style: s.font_style,
            letter_spacing: s.letter_spacing,
            text_align: s.text_align,
            text_direction: s.text_direction,
            text_shadows: s.text_shadows.clone(),
            text_transform: s.text_transform,
            font_feature_settings: s.font_feature_settings.clone(),
            font_size_adjust: s.font_size_adjust,
        }
    }
}

/// Lowered theme defaults for one `(module_id, tag)` pair.
///
/// Shared rather than cloned per node: only `style` is needed by value (it is
/// the mutable base a node's own rules are applied to), and `variables` is read
/// through, so the per-node cost is one refcount bump plus one `ComputedStyle`
/// clone instead of a deep copy of both.
#[derive(Debug, Default)]
pub(super) struct ThemeComponentDefaults {
    pub(super) style: ComputedStyle,
    pub(super) variables: CustomProperties,
    /// Animation errors in the defaults themselves, for resolvers that
    /// collect them from a cached entry.
    pub(super) animation_diagnostics: Vec<String>,
    /// The last inherited map found to hold every entry of `variables`
    /// unchanged. Descendants of one module share their parent's map, so most
    /// nodes skip re-checking each default variable. Held strongly, so the
    /// pointer cannot be reused by another map while it is recorded.
    pub(super) satisfied_by: RefCell<Option<CustomProperties>>,
}

impl ThemeComponentDefaults {
    pub(super) fn new(style: ComputedStyle, variables: StyleVariables) -> Self {
        Self {
            style,
            variables: if variables.is_empty() {
                CustomProperties::default()
            } else {
                CustomProperties::new(variables)
            },
            animation_diagnostics: Vec::new(),
            satisfied_by: RefCell::new(None),
        }
    }

    pub(super) fn known_satisfied_by(&self, inherited: &CustomProperties) -> bool {
        self.satisfied_by
            .borrow()
            .as_ref()
            .is_some_and(|known| known.ptr_eq(inherited))
    }
}

pub(super) struct SharedThemeDefaultCache {
    lifetime: mesh_core_theme::ThemeRevisionLifetime,
    pub(super) entries: LruCache<SharedThemeDefaultKey, Vec<SharedThemePropDefaults>>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct SharedThemeDefaultKey {
    pub(super) props_fingerprint: u64,
    pub(super) module_id_hash: u64,
    pub(super) tag_hash: u64,
}

pub(super) struct SharedThemePropDefaults {
    pub(super) props: StyleVariables,
    pub(super) module_id: Option<String>,
    pub(super) tag: String,
    pub(super) defaults: Rc<ThemeComponentDefaults>,
}

pub(super) fn style_props_fingerprint(props: &StyleVariables) -> u64 {
    let mut fingerprint = props.len() as u64;
    for (name, value) in props {
        let mut entry = DefaultHasher::new();
        name.hash(&mut entry);
        value.hash(&mut entry);
        fingerprint ^= entry.finish().rotate_left(17);
    }
    fingerprint
}

pub(super) fn shared_theme_key(
    props_fingerprint: u64,
    tag: &str,
    module_id: Option<&str>,
) -> SharedThemeDefaultKey {
    pub(super) fn hash(value: Option<&str>) -> u64 {
        let mut hasher = DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    }
    SharedThemeDefaultKey {
        props_fingerprint,
        module_id_hash: hash(module_id),
        tag_hash: hash(Some(tag)),
    }
}

pub(super) fn shared_theme_defaults(
    revision: u64,
    props_fingerprint: u64,
    props: &StyleVariables,
    tag: &str,
    module_id: Option<&str>,
) -> Option<Rc<ThemeComponentDefaults>> {
    SHARED_THEME_DEFAULT_CACHE.with(|cache| {
        let key = shared_theme_key(props_fingerprint, tag, module_id);
        let mut cache = cache.borrow_mut();
        let revision_cache = cache.get_mut(&revision)?;
        revision_cache
            .entries
            .get(&key)?
            .iter()
            .find(|entry| {
                entry.props == *props && entry.module_id.as_deref() == module_id && entry.tag == tag
            })
            .map(|entry| Rc::clone(&entry.defaults))
    })
}

pub(super) fn remember_shared_theme_defaults(
    theme: &mesh_core_theme::Theme,
    props_fingerprint: u64,
    props: &StyleVariables,
    tag: &str,
    module_id: Option<&str>,
    defaults: &Rc<ThemeComponentDefaults>,
) {
    SHARED_THEME_DEFAULT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let revision = theme.revision();
        if !cache.contains_key(&revision) {
            cache.retain_values(|entry| entry.lifetime.is_live());
            cache.insert(
                revision,
                SharedThemeDefaultCache {
                    lifetime: theme.revision_lifetime(),
                    entries: LruCache::new(MAX_SHARED_THEME_DEFAULTS_PER_REVISION),
                },
            );
        }
        let revision_cache = cache
            .get_mut(&revision)
            .expect("revision cache inserted above");
        let key = shared_theme_key(props_fingerprint, tag, module_id);
        if let Some(entries) = revision_cache.entries.get_mut(&key) {
            if let Some(entry) = entries.iter_mut().find(|entry| {
                entry.props == *props && entry.module_id.as_deref() == module_id && entry.tag == tag
            }) {
                entry.defaults = Rc::clone(defaults);
            } else {
                entries.push(SharedThemePropDefaults {
                    props: props.clone(),
                    module_id: module_id.map(str::to_owned),
                    tag: tag.to_owned(),
                    defaults: Rc::clone(defaults),
                });
            }
        } else {
            revision_cache.entries.insert(
                key,
                vec![SharedThemePropDefaults {
                    props: props.clone(),
                    module_id: module_id.map(str::to_owned),
                    tag: tag.to_owned(),
                    defaults: Rc::clone(defaults),
                }],
            );
        }
    });
}

pub(super) struct RecentThemeDefaults {
    pub(super) module_id: Option<String>,
    pub(super) tag: String,
    pub(super) defaults: Rc<ThemeComponentDefaults>,
}

/// Entries kept in the comparison-keyed front cache. Small enough that a linear
/// scan of short-string compares beats hashing, large enough to cover the
/// handful of tags a surface actually repeats.
pub(super) const THEME_DEFAULT_RECENT_CAPACITY: usize = 8;

pub(super) type ThemeDefaultDiagnosticPrototype = (Rc<ThemeComponentDefaults>, Vec<StyleDiagnostic>);

#[derive(Debug, Clone)]
pub(super) struct CachedThemeString {
    raw: Arc<str>,
    pub(super) color: crate::style::parse::ColorValue,
    pub(super) number: f32,
}

impl std::ops::Deref for CachedThemeString {
    type Target = str;

    fn deref(&self) -> &str {
        &self.raw
    }
}

impl AsRef<str> for CachedThemeString {
    fn as_ref(&self) -> &str {
        &self.raw
    }
}

#[derive(Debug, Clone)]
pub(super) enum CachedThemeTokenValue {
    Missing,
    Error(Arc<str>),
    String(CachedThemeString),
    Number(f64),
    Bool(bool),
}

impl CachedThemeTokenValue {
    pub(super) fn from_resolution(value: Result<Option<TokenValue>, ThemeTokenError>) -> Self {
        match value {
            Ok(Some(TokenValue::String(value))) => Self::String(CachedThemeString {
                color: crate::style::parse::parse_color_value(&value)
                    .unwrap_or(crate::style::parse::ColorValue::TRANSPARENT),
                number: crate::style::parse::parse_px(&value),
                raw: Arc::from(value),
            }),
            Ok(Some(TokenValue::Number(value))) => Self::Number(value),
            Ok(Some(TokenValue::Bool(value))) => Self::Bool(value),
            Ok(None) => Self::Missing,
            Err(error) => Self::Error(Arc::from(error.to_string())),
        }
    }

    pub(super) fn is_missing(&self) -> bool {
        matches!(self, Self::Missing | Self::Error(_))
    }
}

/// Inputs to a style already held by a finalized memo node. No style value is
/// copied on a hit; inheritance and the cascade revision are checked separately.
#[derive(Debug, Clone)]
pub(crate) struct FinalizedStyle {
    tag: String,
    classes: Vec<String>,
    id: Option<String>,
    inline_style: Option<String>,
    parts: Option<String>,
    hidden: Option<String>,
    promoted: (bool, bool),
    module_id: Option<String>,
    state: crate::tree::NodeState,
    parent: Option<ParentInheritedStyle>,
    theme_revision: u64,
    index_revision: u64,
    props: CustomProperties,
    container: super::index::ContainerKey,
}

fn container_key(
    index: &StyleRuleIndex,
    resolver: &super::StyleResolver<'_>,
    context: StyleContext,
) -> super::index::ContainerKey {
    // Matching divides the UI scale out the same way.
    let scale = resolver.theme.ui_scale();
    index.container_key(context.container_width / scale, context.container_height / scale)
}

impl FinalizedStyle {
    pub(crate) fn matches_node(&self, node: &crate::tree::WidgetNode) -> bool {
        self.hidden.as_deref() == node.attributes.get(Prop::Hidden).map(String::as_str)
            && self.promoted == (node.is_promoted_popover(), node.is_promoted_window())
            && self.tag == node.tag
            && self.module_id.as_deref() == node.module_id()
            && self.id.as_deref() == node.attributes.get(Prop::Id).map(String::as_str)
            && self.inline_style.as_deref() == node.attributes.get(Prop::Style).map(String::as_str)
            && self.parts.as_deref() == node.attributes.get(Prop::Part).map(String::as_str)
            && self.state == node.state
            && self.classes.iter().map(String::as_str).eq(node
                .attributes
                .get(Prop::Class)
                .into_iter()
                .flat_map(|s| s.split_whitespace()))
    }

    pub(super) fn new(
        node: &crate::tree::WidgetNode,
        parent: Option<&ParentInheritedStyle>,
        resolver: &super::StyleResolver<'_>,
        index: &StyleRuleIndex,
        context: StyleContext,
    ) -> Self {
        Self {
            tag: node.tag.clone(),
            classes: node
                .attributes
                .get(Prop::Class)
                .map(|s| s.split_whitespace().map(str::to_owned).collect())
                .unwrap_or_default(),
            id: node.attributes.get(Prop::Id).cloned(),
            inline_style: node.attributes.get(Prop::Style).cloned(),
            parts: node.attributes.get(Prop::Part).cloned(),
            hidden: node.attributes.get(Prop::Hidden).cloned(),
            promoted: (node.is_promoted_popover(), node.is_promoted_window()),
            module_id: node.module_id().map(str::to_owned),
            state: node.state,
            parent: parent.cloned(),
            theme_revision: resolver.theme.revision(),
            index_revision: index.revision,
            props: resolver.shared_props().clone(),
            container: container_key(index, resolver, context),
        }
    }

    pub(super) fn same_environment(
        &self,
        parent: Option<&ParentInheritedStyle>,
        resolver: &super::StyleResolver<'_>,
        index: &StyleRuleIndex,
        context: StyleContext,
    ) -> bool {
        self.theme_revision == resolver.theme.revision()
            && self.index_revision == index.revision
            && self.container == container_key(index, resolver, context)
            && self.props == *resolver.shared_props()
            && self.parent.as_ref() == parent
    }

    pub(super) fn same_matching_rules(
        &self,
        node: &mut crate::tree::WidgetNode,
        rules: &[mesh_core_component::style::StyleRule],
        index: &StyleRuleIndex,
        context: StyleContext,
        resolver: &super::StyleResolver<'_>,
    ) -> bool {
        if self.hidden.as_deref() != node.attributes.get(Prop::Hidden).map(String::as_str)
            || self.promoted != (node.is_promoted_popover(), node.is_promoted_window())
        {
            return false;
        }
        let attrs = StyleNodeAttrs::from_node(node);
        if self.tag != attrs.tag
            || self.id.as_deref() != attrs.id
            || self.inline_style.as_deref() != attrs.inline_style
            || self.parts.as_deref() != attrs.parts
            || self.module_id.as_deref() != attrs.module_id
        {
            return false;
        }
        let mut old = StyleNodeAttrs::new(&self.tag, &self.classes, self.id.as_deref(), self.state);
        old.module_id = self.module_id.as_deref();
        old.parts = self.parts.as_deref();
        index.changed_dependencies_preserve_matches(rules, &old, &attrs, context)
            && resolver.theme_dependencies_preserve_matches(
                self.module_id.as_deref(),
                &old,
                &attrs,
                context,
            )
    }
}

/// Keep only the most recently used theme revision in this thread's shared
/// theme caches. A profile or theme switch leaves the previous theme's
/// resolved values and component defaults behind until sixteen more
/// revisions push them out; nothing reads them again unless that theme
/// returns, which resolves them anew.
pub fn retain_latest_theme_style_caches() {
    SHARED_THEME_VALUE_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        while cache.len() > 1 {
            cache.pop_lru();
        }
    });
    SHARED_THEME_DEFAULT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        while cache.len() > 1 {
            cache.pop_lru();
        }
    });
}
