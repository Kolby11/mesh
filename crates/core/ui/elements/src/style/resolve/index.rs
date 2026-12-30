use super::attrs::*;
use super::cache::*;
use super::declaration::*;
use super::literal::*;
use super::matching::*;
use super::state::*;
use crate::style::*;
use mesh_core_component::style::{Combinator, Declaration, Selector, StyleRule, StyleValue};
use std::sync::{Arc, OnceLock};

type HashMap<K, V> = std::collections::HashMap<K, V, ahash::RandomState>;

/// Bucketed view of style rules for candidate filtering.
///
/// The index owns its keys, so it can be cached across restyle passes — the
/// caller provides the rules slice it was built from for each lookup and the
/// index validates identity through `is_for()`.
#[derive(Debug, Clone)]
pub struct StyleRuleIndex {
    pub(super) revision: u64,
    class_to_rules: HashMap<String, Vec<usize>>,
    /// A copy of the rules the index was built from, compared on every
    /// lookup in case a different rule list now lives at the same address.
    /// `None` for an index whose owner drops it together with its rules.
    rules_snapshot: Option<Vec<StyleRule>>,
    pub(super) rules_ptr: usize,
    pub(super) rules_len: usize,
    pub(super) tag: HashMap<String, Vec<usize>>,
    pub(super) class: HashMap<String, Vec<usize>>,
    pub(super) id: HashMap<String, Vec<usize>>,
    pub(super) state: Vec<(u32, Vec<usize>)>,
    /// Reverse index: maps individual state bits (e.g., STATE_HOVERED=1)
    /// to the rule indices that depend on that specific state.
    /// Separates per-bit dependencies from the combined bitmask entries
    /// in `state` used for forward candidate-rule lookup.
    pub(super) state_to_rules: HashMap<u32, Vec<usize>>,
    pub(super) fallback: Vec<usize>,
    /// `host::part` rules by part name. Only part nodes consult these, and
    /// part nodes consult nothing else.
    pub(super) pseudo_element: HashMap<String, Vec<usize>>,
    // The index covers every component in a module, including unopened pages.
    pub(super) declarations: Vec<OnceLock<Box<[IndexedDeclaration]>>>,
    pub(super) selector_diagnostics: Vec<OnceLock<Box<str>>>,
    /// Distinct container queries of the rule set, in first-use order.
    container_queries: Vec<mesh_core_component::style::ContainerQuery>,
    /// Ancestry matching for combinator rules; `None` when the rule set has
    /// none, which keeps every combinator cost off ordinary stylesheets.
    combinators: Option<Box<CombinatorTable>>,
}

/// The most combinator left-hand sides one rule set can number; a rule
/// whose ancestor side would need another never matches.
const MAX_COMBINATOR_PREFIXES: usize = 128;

/// Every distinct left-hand side of the rule set's combinator selectors,
/// numbered for [`SelectorAncestry`] bits.
#[derive(Debug, Clone, Default)]
struct CombinatorTable {
    prefixes: Vec<CombinatorPrefix>,
    /// Per rule: how its subject links to an ancestor prefix.
    rule_links: Vec<RuleLink>,
    /// Prefixes some `>` links to: a node passes its own matches of these to
    /// its children.
    child_mask: u128,
    /// Prefixes some descendant combinator links to: they accumulate down
    /// the tree.
    descendant_mask: u128,
    /// Class atoms of every compound of a combinator selector. A change to
    /// one may flip a prefix match the node's descendants depend on.
    class_dependencies: std::collections::HashSet<String>,
    state_dependencies: u32,
}

#[derive(Debug, Clone, PartialEq)]
struct CombinatorPrefix {
    compound: Selector,
    link: Option<AncestorLink>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AncestorLink {
    combinator: Combinator,
    prefix: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuleLink {
    None,
    Linked(AncestorLink),
    /// The rule set ran out of prefix bits for this rule's ancestor side.
    Unmatchable,
}

impl AncestorLink {
    fn satisfied(self, ancestry: &SelectorAncestry) -> bool {
        let bit = 1u128 << self.prefix;
        match self.combinator {
            Combinator::Child => ancestry.parent & bit != 0,
            Combinator::Descendant => ancestry.ancestors & bit != 0,
        }
    }
}

impl CombinatorTable {
    fn build(rules: &[StyleRule]) -> Option<Box<Self>> {
        if !rules
            .iter()
            .any(|rule| matches!(rule.selector, Selector::Complex(..)))
        {
            return None;
        }
        let mut table = Self::default();
        for rule in rules {
            let link = match &rule.selector {
                Selector::Complex(ancestor, combinator, _) => {
                    for compound in rule.selector.compounds() {
                        table.collect_dependencies(compound);
                    }
                    match table.intern(ancestor) {
                        Some(prefix) => RuleLink::Linked(table.link(*combinator, prefix)),
                        None => {
                            tracing::warn!(
                                selector = %rule.selector,
                                "style rule set has more than {MAX_COMBINATOR_PREFIXES} \
                                 combinator ancestors; this rule never matches"
                            );
                            RuleLink::Unmatchable
                        }
                    }
                }
                _ => RuleLink::None,
            };
            table.rule_links.push(link);
        }
        Some(Box::new(table))
    }

    fn link(&mut self, combinator: Combinator, prefix: u8) -> AncestorLink {
        match combinator {
            Combinator::Child => self.child_mask |= 1u128 << prefix,
            Combinator::Descendant => self.descendant_mask |= 1u128 << prefix,
        }
        AncestorLink { combinator, prefix }
    }

    /// The bit for `selector` as an ancestor side, numbering it and its own
    /// ancestor sides on first use.
    fn intern(&mut self, selector: &Selector) -> Option<u8> {
        let prefix = match selector {
            Selector::Complex(ancestor, combinator, compound) => {
                let ancestor = self.intern(ancestor)?;
                CombinatorPrefix {
                    compound: (**compound).clone(),
                    link: Some(self.link(*combinator, ancestor)),
                }
            }
            compound => CombinatorPrefix {
                compound: compound.clone(),
                link: None,
            },
        };
        if let Some(existing) = self.prefixes.iter().position(|known| *known == prefix) {
            return Some(existing as u8);
        }
        if self.prefixes.len() == MAX_COMBINATOR_PREFIXES {
            return None;
        }
        self.prefixes.push(prefix);
        Some((self.prefixes.len() - 1) as u8)
    }

    fn collect_dependencies(&mut self, selector: &Selector) {
        match selector {
            Selector::Class(class) => {
                self.class_dependencies.insert(class.clone());
            }
            Selector::State(_, name) => {
                self.state_dependencies |= state_name_bit(name).unwrap_or(0);
            }
            Selector::Compound(parts) => {
                for part in parts {
                    self.collect_dependencies(part);
                }
            }
            Selector::PseudoElement(host, _) => self.collect_dependencies(host),
            Selector::Complex(ancestor, _, subject) => {
                self.collect_dependencies(ancestor);
                self.collect_dependencies(subject);
            }
            Selector::Tag(_) | Selector::Id(_) | Selector::Universal | Selector::Module(_) => {}
        }
    }
}

/// What a container size means to a rule set: which of its container queries
/// match. Sizes with the same outcome resolve every node identically, so a
/// resize that crosses no breakpoint keeps every cached style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerKey {
    Matches(u128),
    /// More distinct queries than the mask holds; keyed on the exact size.
    Size(u32, u32),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StyleRuleAttribution {
    pub(super) entries: Vec<StyleRuleAttributionEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StyleRuleAttributionEntry {
    pub selector: String,
    pub match_count: u64,
    pub elapsed_micros: u64,
}

impl StyleRuleAttribution {
    pub fn new(rules: &[StyleRule]) -> Self {
        Self {
            entries: rules
                .iter()
                .map(|rule| StyleRuleAttributionEntry {
                    selector: selector_to_diagnostic_string(&rule.selector),
                    ..StyleRuleAttributionEntry::default()
                })
                .collect(),
        }
    }

    pub fn entries(&self) -> impl Iterator<Item = &StyleRuleAttributionEntry> {
        self.entries.iter().filter(|entry| entry.match_count > 0)
    }

    pub(super) fn record(&mut self, rule_idx: usize, elapsed: std::time::Duration) {
        let Some(entry) = self.entries.get_mut(rule_idx) else {
            return;
        };
        entry.match_count = entry.match_count.saturating_add(1);
        entry.elapsed_micros = entry
            .elapsed_micros
            .saturating_add(elapsed.as_micros().min(u128::from(u64::MAX)) as u64);
    }
}

impl StyleRuleIndex {
    pub fn new(rules: &[StyleRule]) -> Self {
        let mut index = Self::build(rules);
        index.rules_snapshot = Some(rules.to_vec());
        index
    }

    /// An index for rules that its owner keeps unchanged and drops together
    /// with it. Lookups then identify the rules by address and length alone,
    /// without comparing their content; the caller must discard the index
    /// before it mutates, replaces or frees `rules`.
    pub fn for_owned_rules(rules: &[StyleRule]) -> Self {
        Self::build(rules)
    }

    fn build(rules: &[StyleRule]) -> Self {
        let mut index = Self {
            revision: {
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            },
            class_to_rules: HashMap::default(),
            rules_snapshot: None,
            rules_ptr: rules.as_ptr() as usize,
            rules_len: rules.len(),
            tag: HashMap::default(),
            class: HashMap::default(),
            id: HashMap::default(),
            state: Vec::new(),
            state_to_rules: HashMap::default(),
            fallback: Vec::new(),
            pseudo_element: HashMap::default(),
            declarations: vec![OnceLock::new(); rules.len()],
            selector_diagnostics: vec![OnceLock::new(); rules.len()],
            container_queries: Vec::new(),
            combinators: CombinatorTable::build(rules),
        };
        for query in rules.iter().filter_map(|rule| rule.container_query) {
            if !index.container_queries.contains(&query) {
                index.container_queries.push(query);
            }
        }
        for (idx, rule) in rules.iter().enumerate() {
            index.index_selector(idx, &rule.selector);
            index.index_class_dependencies(idx, &rule.selector);
        }
        index
    }

    fn index_class_dependencies(&mut self, idx: usize, selector: &Selector) {
        match selector {
            Selector::Class(class) => self
                .class_to_rules
                .entry(class.clone())
                .or_default()
                .push(idx),
            Selector::Compound(parts) => {
                for part in parts {
                    self.index_class_dependencies(idx, part);
                }
            }
            Selector::PseudoElement(host, _) => self.index_class_dependencies(idx, host),
            Selector::Complex(ancestor, _, subject) => {
                self.index_class_dependencies(idx, ancestor);
                self.index_class_dependencies(idx, subject);
            }
            _ => {}
        }
    }

    /// Whether changes to class/state inputs leave the matched rule set intact.
    /// Reverse dependencies include every compound atom, independently of the
    /// forward bucket chosen to find candidates. Both selector entry and exit
    /// are tested, including container conditions.
    ///
    /// Like [`Self::for_each_candidate_rule`], this checks only slice address
    /// and length in O(1); callers caching an index across passes must validate
    /// rule contents once per pass via [`Self::is_for`] or `ensure_index()`.
    pub fn changed_dependencies_preserve_matches(
        &self,
        rules: &[StyleRule],
        old: &StyleNodeAttrs<'_>,
        new: &StyleNodeAttrs<'_>,
        context: StyleContext,
    ) -> bool {
        if old.tag != new.tag || old.id != new.id || old.context != new.context {
            return false;
        }
        if old.state_mask == new.state_mask && old.classes.iter().eq(new.classes.iter()) {
            return true;
        }
        if self.rules_ptr != rules.as_ptr() as usize || self.rules_len != rules.len() {
            return false;
        }
        debug_assert!(self.is_for(rules));
        // A combinator atom may flip a prefix match that only the node's
        // descendants see; re-resolving the node recomputes what it passes
        // them.
        if let Some(table) = &self.combinators {
            if (old.state_mask ^ new.state_mask) & table.state_dependencies != 0 {
                return false;
            }
            if old
                .classes
                .iter()
                .chain(new.classes.iter())
                .any(|class| {
                    old.has_class(class) != new.has_class(class)
                        && table.class_dependencies.contains(class)
                })
            {
                return false;
            }
        }
        // A host's part rules restyle its parts, so their host half counts
        // as one of the host's own dependencies.
        let unchanged = |idx: usize| {
            rule_matches_host(&rules[idx], old, context)
                == rule_matches_host(&rules[idx], new, context)
        };
        for class in old.classes.iter().chain(new.classes.iter()) {
            if old.has_class(class) != new.has_class(class)
                && self
                    .class_to_rules
                    .get(class)
                    .is_some_and(|rules| rules.iter().any(|&idx| !unchanged(idx)))
            {
                return false;
            }
        }
        let changed_state = old.state_mask ^ new.state_mask;
        if changed_state != 0 {
            for (&bit, rules) in &self.state_to_rules {
                if changed_state & bit != 0 && rules.iter().any(|&idx| !unchanged(idx)) {
                    return false;
                }
            }
        }
        true
    }

    /// `width` and `height` are the container size in the units the rules'
    /// queries are written in (after dividing out the theme's UI scale).
    pub(super) fn container_key(&self, width: f32, height: f32) -> ContainerKey {
        if self.container_queries.len() > 128 {
            return ContainerKey::Size(width.to_bits(), height.to_bits());
        }
        ContainerKey::Matches(
            self.container_queries
                .iter()
                .enumerate()
                .filter(|(_, query)| query.matches(width, height))
                .fold(0, |mask, (bit, _)| mask | 1u128 << bit),
        )
    }

    /// The ancestry a node resolves with under this index: `incoming` when
    /// this index numbered it, no matches when another did, and the default
    /// when the rule set has no combinators.
    pub(super) fn effective_ancestry(&self, incoming: SelectorAncestry) -> SelectorAncestry {
        match &self.combinators {
            None => SelectorAncestry::default(),
            Some(_) if incoming.revision == self.revision => incoming,
            Some(_) => SelectorAncestry {
                revision: self.revision,
                ..SelectorAncestry::default()
            },
        }
    }

    /// Whether rule `idx`'s ancestor side holds for a node resolving with
    /// `ancestry` (from [`Self::effective_ancestry`]). Rules without a
    /// combinator always hold.
    pub(super) fn ancestry_satisfies(&self, idx: usize, ancestry: &SelectorAncestry) -> bool {
        let Some(table) = &self.combinators else {
            return true;
        };
        match table.rule_links.get(idx) {
            Some(RuleLink::Linked(link)) => link.satisfied(ancestry),
            Some(RuleLink::Unmatchable) => false,
            Some(RuleLink::None) | None => true,
        }
    }

    /// The ancestry a node resolving with `ancestry` passes to its children:
    /// the prefixes it matches itself, joined to those its ancestors match.
    pub(super) fn child_ancestry(
        &self,
        attrs: &StyleNodeAttrs<'_>,
        ancestry: SelectorAncestry,
    ) -> SelectorAncestry {
        let Some(table) = &self.combinators else {
            return SelectorAncestry::default();
        };
        let mut own = 0u128;
        if attrs.pseudo_element.is_none() {
            for (bit, prefix) in table.prefixes.iter().enumerate() {
                if prefix.link.is_none_or(|link| link.satisfied(&ancestry))
                    && host_selector_matches(&prefix.compound, attrs)
                {
                    own |= 1u128 << bit;
                }
            }
        }
        SelectorAncestry {
            revision: self.revision,
            parent: own & table.child_mask,
            ancestors: (ancestry.ancestors | own) & table.descendant_mask,
        }
    }

    /// Identifies this compiled rule set across clones. Rebuilding the index assigns a new revision.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Returns true when this index was built from the given rules slice
    /// with identical contents. In-place edits invalidate compiled declarations.
    pub fn is_for(&self, rules: &[StyleRule]) -> bool {
        self.rules_ptr == rules.as_ptr() as usize
            && self.rules_len == rules.len()
            && self
                .rules_snapshot
                .as_deref()
                .is_none_or(|snapshot| snapshot == rules)
    }

    pub fn for_each_candidate_rule<'a>(
        &self,
        rules: &'a [StyleRule],
        attrs: &StyleNodeAttrs,
        mut visit: impl FnMut(&'a StyleRule),
    ) {
        self.for_each_candidate_rule_index(attrs, |idx| {
            if let Some(rule) = rules.get(idx) {
                visit(rule);
            }
        });
    }

    pub(super) fn for_each_candidate_bucket<'a>(
        &'a self,
        attrs: &StyleNodeAttrs,
        mut visit: impl FnMut(&'a [usize]),
    ) {
        if let Some(part) = attrs.pseudo_element {
            if let Some(rules) = self.pseudo_element.get(part) {
                visit(rules);
            }
            return;
        }
        if !self.fallback.is_empty() {
            visit(&self.fallback);
        }
        if let Some(tag) = self.tag.get(attrs.tag) {
            visit(tag);
        }
        for class in attrs.classes.iter() {
            if let Some(class_ids) = self.class.get(class) {
                visit(class_ids);
            }
        }
        if let Some(id) = attrs.id()
            && let Some(id_ids) = self.id.get(id)
        {
            visit(id_ids);
        }
        for (state_bit, state_ids) in &self.state {
            if attrs.state_mask & *state_bit != 0 {
                visit(state_ids);
            }
        }
    }

    pub(super) fn for_each_candidate_rule_index(
        &self,
        attrs: &StyleNodeAttrs,
        mut visit: impl FnMut(usize),
    ) {
        // Keep the common one-bucket case allocation- and scratch-free. Only
        // borrow the thread-local merge buffer after a second bucket appears;
        // multi-bucket candidates still use the source-order-independent
        // sort/dedup path below.
        let mut first_bucket = None;
        let mut multiple_buckets = false;
        self.for_each_candidate_bucket(attrs, |bucket| {
            if let Some(first) = first_bucket {
                if !multiple_buckets {
                    CANDIDATE_RULE_SCRATCH.with(|scratch| {
                        let mut ids = scratch.borrow_mut();
                        ids.clear();
                        ids.extend_from_slice(first);
                        ids.extend_from_slice(bucket);
                    });
                    multiple_buckets = true;
                } else {
                    CANDIDATE_RULE_SCRATCH.with(|scratch| {
                        scratch.borrow_mut().extend_from_slice(bucket);
                    });
                }
            } else {
                first_bucket = Some(bucket);
            }
        });

        if !multiple_buckets {
            if let Some(bucket) = first_bucket {
                for &idx in bucket {
                    visit(idx);
                }
            }
            return;
        }

        CANDIDATE_RULE_SCRATCH.with(|scratch| {
            let mut ids = scratch.borrow_mut();
            ids.sort_unstable();
            ids.dedup();
            for &idx in ids.iter() {
                visit(idx);
            }
        });
    }

    pub(super) fn declarations(&self, idx: usize, rule: &StyleRule) -> &[IndexedDeclaration] {
        self.declarations[idx].get_or_init(|| {
            rule.declarations
                .iter()
                .map(IndexedDeclaration::from_declaration)
                .collect()
        })
    }

    pub(super) fn selector_diagnostic(&self, idx: usize, rule: &StyleRule) -> &str {
        self.selector_diagnostics[idx]
            .get_or_init(|| selector_to_diagnostic_string(&rule.selector).into_boxed_str())
    }

    pub(super) fn index_selector(&mut self, idx: usize, selector: &Selector) {
        // State dependencies drive invalidation; a structural class/id bucket
        // still supplies the candidate filter for a compound selector.
        let mut dependencies = selector_state_dependencies(selector);
        while dependencies != 0 {
            let bit = 1 << dependencies.trailing_zeros();
            self.state_to_rules.entry(bit).or_default().push(idx);
            dependencies &= !bit;
        }
        match selector_index_key(selector) {
            Some(SelectorIndexKey::Tag(tag)) => {
                self.tag.entry(tag.to_string()).or_default().push(idx)
            }
            Some(SelectorIndexKey::Class(class)) => {
                self.class.entry(class.to_string()).or_default().push(idx)
            }
            Some(SelectorIndexKey::Id(id)) => self.id.entry(id.to_string()).or_default().push(idx),
            Some(SelectorIndexKey::State(state)) => self.index_state_selector(idx, state),
            Some(SelectorIndexKey::PseudoElement(part)) => self
                .pseudo_element
                .entry(part.to_string())
                .or_default()
                .push(idx),
            None => self.fallback.push(idx),
        }
    }

    pub(super) fn index_state_selector(&mut self, idx: usize, state: &str) {
        let Some(state_bit) = state_name_bit(state) else {
            return;
        };
        if let Some((_, ids)) = self
            .state
            .iter_mut()
            .find(|(existing_bit, _)| *existing_bit == state_bit)
        {
            ids.push(idx);
        } else {
            self.state.push((state_bit, vec![idx]));
        }
    }

    /// Returns the indices of all rules that depend on the given state bit.
    ///
    /// This is an O(1) reverse lookup — no iteration over rules needed.
    /// Returns an empty slice if no rules reference this state bit.
    pub fn rules_for_state_bit(&self, bit: u32) -> &[usize] {
        self.state_to_rules
            .get(&bit)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }
}

#[derive(Debug, Clone)]
pub(super) struct IndexedDeclaration {
    pub(super) property: IndexedProperty,
    pub(super) value: StyleValue,
    pub(super) literal: LiteralCache,
}

fn selector_state_dependencies(selector: &Selector) -> u32 {
    match selector {
        Selector::State(_, name) => state_name_bit(name).unwrap_or(0),
        Selector::Compound(parts) => parts
            .iter()
            .fold(0, |mask, part| mask | selector_state_dependencies(part)),
        Selector::PseudoElement(host, _) => selector_state_dependencies(host),
        Selector::Complex(ancestor, _, subject) => {
            selector_state_dependencies(ancestor) | selector_state_dependencies(subject)
        }
        _ => 0,
    }
}

#[derive(Debug, Clone)]
pub(super) enum IndexedProperty {
    Custom(String),
    Lowered {
        name: String,
        strict_animation: bool,
        /// `background-image` or `mask-image`, whose resolved value is
        /// checked before it applies.
        checks_value: bool,
        literal_property: Option<LiteralProperty>,
    },
    StaticDiagnostic {
        property: String,
        message: String,
    },
}

#[derive(Clone)]
pub(super) enum CachedInlineStyle {
    Declarations(Arc<[IndexedDeclaration]>),
    Error(Arc<str>),
}

pub(super) struct CachedThemeDefaultDeclarations {
    /// The cache key includes the map address because immutable theme defaults
    /// keep it stable for their lifetime. Retaining entries across more theme
    /// churn makes allocator address reuse possible, though, so preserve the
    /// source map to reject a stale pointer-key hit before returning it.
    pub(super) source: mesh_core_theme::ComponentDefaults,
    pub(super) declarations: Arc<[IndexedDeclaration]>,
}

pub(super) fn cached_inline_style(source: &str) -> CachedInlineStyle {
    INLINE_STYLE_CACHE.with(|cache| {
        if let Some(cached) = cache.borrow_mut().get(source).cloned() {
            return cached;
        }

        let parsed = match mesh_core_component::parse_inline_style(source) {
            Ok(declarations) => CachedInlineStyle::Declarations(
                declarations
                    .iter()
                    .map(IndexedDeclaration::from_declaration)
                    .collect::<Vec<_>>()
                    .into(),
            ),
            Err(error) => CachedInlineStyle::Error(Arc::from(error.to_string())),
        };
        let mut cache = cache.borrow_mut();
        cache.insert(Arc::from(source), parsed.clone());
        parsed
    })
}

/// True when a literal style value still mentions a `var(` or `prop(`
/// reference and therefore cannot be consumed directly.
///
/// `str::contains(&str)` builds a two-way substring searcher per call, and this
/// question is asked twice for every literal declaration on every node. One
/// byte scan answers both halves with the same result.
pub(super) fn references_style_function(value: &str) -> bool {
    let bytes = value.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte != b'(' {
            continue;
        }
        if index >= 3 && &bytes[index - 3..index] == b"var" {
            return true;
        }
        if index >= 4 && &bytes[index - 4..index] == b"prop" {
            return true;
        }
    }
    false
}

impl IndexedDeclaration {
    pub(super) fn from_declaration(decl: &Declaration) -> Self {
        Self {
            property: IndexedProperty::from_property(&decl.property, &decl.value),
            value: decl.value.clone(),
            literal: LiteralCache::new(typed_literal_value(&decl.property, &decl.value)),
        }
    }
}

/// Lower theme defaults once per immutable theme revision. Theme defaults are
/// represented as string maps at the theme boundary, but style resolution
/// needs their indexed property and classified value forms. Rebuilding those
/// temporary declarations for each resolver cold path needlessly allocates.
///
/// The theme revision changes before mutable theme data is exposed, and a
/// component-default map has a stable address for the lifetime of that theme,
/// so the pair safely identifies this lowered representation.
pub(super) fn indexed_theme_defaults(
    revision: u64,
    defaults: &mesh_core_theme::ComponentDefaults,
) -> Arc<[IndexedDeclaration]> {
    let key = (revision, std::ptr::from_ref(defaults).cast::<()>() as usize);
    THEME_DEFAULT_DECLARATION_CACHE.with(|cache| {
        if let Some(cached) = cache.borrow_mut().get(&key)
            && cached.source == *defaults
        {
            return Arc::clone(&cached.declarations);
        }

        let declarations: Arc<[IndexedDeclaration]> = defaults
            .iter()
            .map(|(property, value)| {
                let value = classify_theme_style_value(value);
                IndexedDeclaration {
                    property: IndexedProperty::from_property(property, &value),
                    literal: LiteralCache::new(typed_literal_value(property, &value)),
                    value,
                }
            })
            .collect::<Vec<_>>()
            .into();

        let mut cache = cache.borrow_mut();
        cache.insert(
            key,
            CachedThemeDefaultDeclarations {
                source: defaults.clone(),
                declarations: Arc::clone(&declarations),
            },
        );
        declarations
    })
}

impl IndexedProperty {
    pub(super) fn from_property(property: &str, value: &StyleValue) -> Self {
        if property.starts_with("--") {
            return Self::Custom(property.to_owned());
        }
        if let Some(status) = style_profile_status(property) {
            match status {
                StyleProfileStatus::Implemented => {}
                StyleProfileStatus::DiagnosticOnly => {
                    return Self::StaticDiagnostic {
                        property: property.to_owned(),
                        message: format!(
                            "diagnostic-only CSS property '{property}' is accepted by the parser but not lowered into ComputedStyle"
                        ),
                    };
                }
                StyleProfileStatus::Deferred => {
                    return Self::StaticDiagnostic {
                        property: property.to_owned(),
                        message: format!(
                            "deferred CSS property '{property}' is accepted by the parser but not lowered in the current painter profile"
                        ),
                    };
                }
                StyleProfileStatus::OutOfScope => {
                    return Self::StaticDiagnostic {
                        property: property.to_owned(),
                        message: format!(
                            "unsupported CSS property '{property}' is out-of-scope for the MESH shell CSS profile"
                        ),
                    };
                }
            }
        }
        if !is_supported_css_property(property) {
            return Self::StaticDiagnostic {
                property: property.to_owned(),
                message: format!("unsupported CSS property '{property}'"),
            };
        }
        if contains_deprecated_token_reference(value) {
            return Self::StaticDiagnostic {
                property: property.to_owned(),
                message: "deprecated token() references are not supported; use var(--...)"
                    .to_owned(),
            };
        }
        Self::Lowered {
            name: property.to_owned(),
            strict_animation: is_strict_animation_property(property),
            checks_value: super::declaration::has_value_check(property),
            literal_property: LiteralProperty::from_name(property),
        }
    }
}

pub(super) enum SelectorIndexKey<'a> {
    Tag(&'a str),
    Class(&'a str),
    Id(&'a str),
    State(&'a str),
    PseudoElement(&'a str),
}

/// The container-query outcome of `rules` for `context` (in device-independent
/// container units before the theme's UI scale is divided out), with the
/// revision of the rule index it was computed against. Two equal results
/// resolve every node's style identically.
pub fn container_query_key(
    rules: &[StyleRule],
    cache: &mut Option<StyleRuleIndex>,
    context: StyleContext,
    ui_scale: f32,
) -> (u64, ContainerKey) {
    let index = ensure_index(rules, cache);
    (
        index.revision,
        index.container_key(
            context.container_width / ui_scale,
            context.container_height / ui_scale,
        ),
    )
}

pub(super) fn ensure_index<'cache>(
    rules: &[StyleRule],
    cache: &'cache mut Option<StyleRuleIndex>,
) -> &'cache StyleRuleIndex {
    let needs_rebuild = !cache.as_ref().is_some_and(|index| index.is_for(rules));
    if needs_rebuild {
        *cache = Some(StyleRuleIndex::new(rules));
    }
    cache.as_ref().expect("index populated above")
}
