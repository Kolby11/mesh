use super::*;
use mesh_core_component::style::StyleValue;
use mesh_core_theme::Theme;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

mod attrs;
mod cache;
mod declaration;
mod index;
mod literal;
mod matching;
mod node;
mod state;
mod subtree;
mod value;

pub use attrs::StyleNodeAttrs;
pub(super) use declaration::lowered_css_properties;
pub use index::{
    ContainerKey, StyleRuleAttribution, StyleRuleAttributionEntry, StyleRuleIndex,
    container_query_key,
};
pub use matching::selector_matches_attrs;
pub(super) use value::ResolutionContext;

pub(crate) use cache::FinalizedStyle;
pub use cache::{AmbientContextGuard, ambient_context, retain_latest_theme_style_caches};
use cache::*;

/// Whether a diagnostic concerns animation: its property animates, or it names
/// an `animation.*` token.
fn is_animation_diagnostic(property: &str, message: &str) -> bool {
    property.starts_with("animation") || message.contains("animation.")
}

/// Resolves style values against a theme's design tokens.
pub struct StyleResolver<'a> {
    user_declarations: Vec<Vec<index::IndexedDeclaration>>,
    /// Distinct animation errors met while resolving, when requested.
    animation_diagnostics: Option<RefCell<Vec<String>>>,
    reuse_finalized: bool,
    incremental_matching: bool,
    theme_rule_indexes: RefCell<
        HashMap<Option<String>, (Vec<mesh_core_component::style::StyleRule>, StyleRuleIndex)>,
    >,
    /// Lowered declarations of the theme rules this resolver has matched. The
    /// theme is borrowed for the resolver's life, so a rule's address names it.
    theme_rule_declarations: RefCell<
        HashMap<
            *const mesh_core_theme::ThemeStyleRule,
            Arc<[index::IndexedDeclaration]>,
            ahash::RandomState,
        >,
    >,
    pub(in crate::style::resolve) theme: &'a Theme,
    /// Per-instance resolved component-prop values, keyed by `prop_variable_key`
    /// (`--mesh-prop-<name>`). Consulted as a read-only fallback after the
    /// per-node custom-variable scratch. Empty without a `<props>` block.
    pub(in crate::style::resolve) props: Cow<'a, StyleVariables>,
    pub(in crate::style::resolve) props_fingerprint: u64,
    /// `props` as a shared value, built the first time a node's style is
    /// remembered.
    shared_props: std::cell::OnceCell<CustomProperties>,
    pub(in crate::style::resolve) module_variable_cache:
        RefCell<HashMap<String, Vec<(String, StyleValue)>>>,
    /// Comparison-keyed front cache for the shared theme-default cache.
    ///
    /// Every node resolves the defaults for its own `(module_id, tag)`, and a
    /// tree walks long runs of the same pair. The map behind this answers in
    /// two SipHash computations of short strings per node; this answers most
    /// nodes in one or two string comparisons instead.
    pub(in crate::style::resolve) theme_default_recent: RefCell<Vec<RecentThemeDefaults>>,
    pub(in crate::style::resolve) theme_default_diagnostic_cache:
        RefCell<HashMap<String, ThemeDefaultDiagnosticPrototype>>,
    module_theme_default_diagnostic_cache:
        RefCell<HashMap<String, HashMap<String, ThemeDefaultDiagnosticPrototype>>>,
    pub(in crate::style::resolve) theme_reference_cache:
        RefCell<HashMap<String, Arc<str>, ahash::RandomState>>,
    pub(in crate::style::resolve) theme_value_cache:
        RefCell<HashMap<String, CachedThemeTokenValue, ahash::RandomState>>,
}

impl<'a> StyleResolver<'a> {
    pub fn new(theme: &'a Theme) -> Self {
        Self {
            theme,
            user_declarations: theme
                .user_stylesheet()
                .iter()
                .map(|rule| {
                    rule.declarations
                        .iter()
                        .map(|decl| {
                            index::IndexedDeclaration::from_declaration(
                                &mesh_core_component::style::Declaration {
                                    property: decl.property.clone(),
                                    value: mesh_core_component::style::classify_style_value(
                                        &decl.value,
                                    ),
                                },
                            )
                        })
                        .collect()
                })
                .collect(),
            animation_diagnostics: None,
            reuse_finalized: false,
            incremental_matching: false,
            theme_rule_indexes: RefCell::new(HashMap::default()),
            theme_rule_declarations: RefCell::default(),
            props: Cow::Owned(HashMap::default()),
            props_fingerprint: style_props_fingerprint(&HashMap::default()),
            shared_props: std::cell::OnceCell::new(),
            module_variable_cache: RefCell::new(HashMap::default()),
            theme_default_recent: RefCell::new(Vec::new()),
            theme_default_diagnostic_cache: RefCell::new(HashMap::default()),
            module_theme_default_diagnostic_cache: RefCell::new(HashMap::default()),
            theme_reference_cache: RefCell::new(HashMap::default()),
            theme_value_cache: RefCell::new(HashMap::default()),
        }
    }

    fn user_rule_matches(
        &self,
        rule: &mesh_core_theme::parts::PartRule,
        attrs: &StyleNodeAttrs<'_>,
    ) -> bool {
        attrs.module_id == Some(rule.module.as_str())
            && attrs
                .parts
                .is_some_and(|parts| parts.split_whitespace().any(|part| part == rule.part))
            && selector_matches_attrs(&rule.state, attrs)
    }

    fn theme_dependencies_preserve_matches(
        &self,
        module_id: Option<&str>,
        old: &StyleNodeAttrs<'_>,
        new: &StyleNodeAttrs<'_>,
        context: StyleContext,
    ) -> bool {
        for rule in self.theme.user_stylesheet() {
            if self.user_rule_matches(rule, old) != self.user_rule_matches(rule, new) {
                return false;
            }
        }
        if old.state_mask == new.state_mask && old.classes.iter().eq(new.classes.iter()) {
            return true;
        }
        let module_rules = module_id
            .and_then(|id| self.theme.modules().get(id))
            .map(|module| module.rules.as_slice())
            .unwrap_or(&[]);
        if self.theme.style_rules().is_empty() && module_rules.is_empty() {
            return true;
        }
        let mut indexes = self.theme_rule_indexes.borrow_mut();
        let (rules, index) = indexes
            .entry(module_id.map(str::to_owned))
            .or_insert_with(|| {
                let rules = self
                    .theme
                    .style_rules()
                    .iter()
                    .chain(module_rules)
                    .map(|rule| mesh_core_component::style::StyleRule {
                        selector: rule.selector.clone(),
                        declarations: Vec::new(),
                        container_query: None,
                        context: None,
                    })
                    .collect::<Vec<_>>();
                let index = StyleRuleIndex::for_owned_rules(&rules);
                (rules, index)
            });
        index.changed_dependencies_preserve_matches(rules, old, new, context)
    }

    /// Retain selector inputs so targeted class/state updates can consult
    /// reverse dependencies before reapplying the cascade.
    pub fn with_incremental_matching(mut self) -> Self {
        self.incremental_matching = true;
        self
    }

    /// Collect the distinct animation errors of every node resolved from here
    /// on, for [`Self::take_animation_diagnostics`]. A node whose finalized
    /// style is reused is not resolved and reports nothing.
    pub fn with_animation_diagnostics(mut self, enabled: bool) -> Self {
        self.animation_diagnostics = enabled.then(RefCell::default);
        self
    }

    pub fn take_animation_diagnostics(&self) -> Vec<String> {
        self.animation_diagnostics
            .as_ref()
            .map(RefCell::take)
            .unwrap_or_default()
    }

    fn note_animation_diagnostic(&self, property: &str, message: &str) {
        if self.animation_diagnostics.is_some() && is_animation_diagnostic(property, message) {
            self.note_animation_message(message);
        }
    }

    fn note_animation_message(&self, message: &str) {
        if let Some(messages) = &self.animation_diagnostics {
            let mut messages = messages.borrow_mut();
            if !messages.iter().any(|noted| noted == message) {
                messages.push(message.to_owned());
            }
        }
    }

    /// Reuse styles held by validated, pre-animation component memo clones.
    /// Callers must validate the annotated tree bottom-up first. Retained trees
    /// with sampled animation values must use the ordinary restyle path.
    pub fn with_finalized_memo_styles(mut self, enabled: bool) -> Self {
        self.reuse_finalized = enabled;
        self
    }

    /// Attach per-instance component-prop values. `props` is keyed by
    /// `prop_variable_key(name)` and holds the resolved value for each prop.
    pub fn with_props(mut self, props: StyleVariables) -> Self {
        self.props_fingerprint = style_props_fingerprint(&props);
        self.props = Cow::Owned(props);
        self.shared_props = std::cell::OnceCell::new();
        self
    }

    /// Borrow per-instance component props when their owner outlives this
    /// resolver. Shell restyles already retain the map for the full cascade,
    /// so borrowing avoids cloning every key and value on each frame.
    pub fn with_borrowed_props(mut self, props: &'a StyleVariables) -> Self {
        self.props_fingerprint = style_props_fingerprint(props);
        self.props = Cow::Borrowed(props);
        self.shared_props = std::cell::OnceCell::new();
        self
    }

    pub(in crate::style::resolve) fn shared_props(&self) -> &CustomProperties {
        self.shared_props
            .get_or_init(|| CustomProperties::new(self.props.as_ref().clone()))
    }

    /// Fingerprint of the attached component props; equal fingerprints
    /// resolve `prop()` references identically.
    pub fn props_fingerprint(&self) -> u64 {
        self.props_fingerprint
    }
}

#[cfg(test)]
mod tests;
