//! Restricted CSS syntax and lowering shared by themes and components.
//!
//! This module is deliberately renderer-neutral. It parses CSS with one
//! implementation, retains the restricted selector AST used by the element
//! matcher, and lowers declarations/keyframes without depending on the UI
//! component crate. Immutable source lowerings, value classification and
//! keyframe stops are shared; consumers project runtime-specific types.

use cssparser::{Parser, ParserInput, ToCss, Token};
use lightningcss::{
    media_query::{
        MediaFeatureComparison, MediaFeatureName, MediaFeatureValue, Operator,
        QueryFeature as LightningQueryFeature,
    },
    rules::{
        CssRule as LightningCssRule,
        container::{ContainerCondition, ContainerSizeFeature, ContainerSizeFeatureId},
        keyframes::{KeyframeSelector, KeyframesName},
        style::StyleRule as LightningStyleRule,
    },
    stylesheet::{ParserOptions as CssParserOptions, PrinterOptions, StyleSheet},
    traits::ToCss as LightningToCss,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::{cell::RefCell, collections::VecDeque, sync::Arc};

/// The selector subset MESH can match against a single element node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Selector {
    Tag(String),
    Class(String),
    Id(String),
    State(String, String),
    Compound(Vec<Selector>),
    Universal,
    /// `host::name`: a named part of a native control (`slider::thumb`). The
    /// host half matches the control element, including its states.
    PseudoElement(Box<Selector>, String),
    /// Matches nodes authored by this module. Only the runtime adds it, as a
    /// compound part, to keep each module's component styles on that
    /// module's own nodes; it is never parsed and prints as nothing.
    Module(ModuleScope),
    /// `ancestor subject` or `ancestor > subject`. The ancestor side may
    /// itself be complex (`.a .b > .c`); the subject is one compound,
    /// optionally a `host::part`. Only component styles accept it.
    Complex(Box<Selector>, Combinator, Box<Selector>),
}

/// How a complex selector's subject relates to its ancestor side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Combinator {
    /// Whitespace: any ancestor.
    Descendant,
    /// `>`: the parent.
    Child,
}

/// An interned module identity. Every scope for one module id shares one
/// allocation, so equality is a pointer comparison: style matching tests it
/// for every candidate rule of every node.
#[derive(Clone)]
pub struct ModuleScope(Arc<str>);

impl ModuleScope {
    /// The process-wide scope for `module_id`. Module ids are few and long
    /// lived, so the table is never pruned.
    pub fn intern(module_id: &str) -> Self {
        static SCOPES: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<Arc<str>>>> =
            std::sync::OnceLock::new();
        let mut scopes = SCOPES.get_or_init(Default::default).lock().unwrap();
        if let Some(scope) = scopes.get(module_id) {
            return Self(scope.clone());
        }
        let scope: Arc<str> = Arc::from(module_id);
        scopes.insert(scope.clone());
        Self(scope)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn shared(&self) -> &Arc<str> {
        &self.0
    }
}

impl PartialEq for ModuleScope {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ModuleScope {}

impl std::hash::Hash for ModuleScope {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::ptr::hash(Arc::as_ptr(&self.0).cast::<u8>(), state);
    }
}

impl std::fmt::Debug for ModuleScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("ModuleScope").field(&self.as_str()).finish()
    }
}

impl Serialize for ModuleScope {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ModuleScope {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let module_id = String::deserialize(deserializer)?;
        Ok(Self::intern(&module_id))
    }
}

impl Selector {
    /// Whether the selector names a class or id: markup a component may
    /// rename in any release, unlike element types and their states.
    pub fn targets_internals(&self) -> bool {
        match self {
            Self::Class(_) | Self::Id(_) | Self::Complex(..) => true,
            Self::Compound(parts) => parts.iter().any(Self::targets_internals),
            Self::PseudoElement(host, _) => host.targets_internals(),
            Self::Tag(_) | Self::State(..) | Self::Universal | Self::Module(_) => false,
        }
    }

    /// The compound a node must match itself: the subject of a complex
    /// selector, or the selector.
    pub fn subject(&self) -> &Selector {
        match self {
            Self::Complex(_, _, subject) => subject,
            other => other,
        }
    }

    /// Every compound of the selector, ancestors first, subject last.
    pub fn compounds(&self) -> Vec<&Selector> {
        let mut compounds = Vec::new();
        let mut current = self;
        while let Self::Complex(ancestor, _, subject) = current {
            compounds.push(&**subject);
            current = ancestor;
        }
        compounds.push(current);
        compounds.reverse();
        compounds
    }
}

impl std::fmt::Display for Selector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Tag(tag) => write!(f, "{tag}"),
            Self::Class(class) => write!(f, ".{class}"),
            Self::Id(id) => write!(f, "#{id}"),
            Self::State(tag, state) if tag == "*" => write!(f, ":{state}"),
            Self::State(tag, state) => write!(f, "{tag}:{state}"),
            Self::Compound(parts) => parts.iter().try_for_each(|part| write!(f, "{part}")),
            Self::Universal => write!(f, "*"),
            Self::PseudoElement(host, name) => write!(f, "{host}::{name}"),
            Self::Module(_) => Ok(()),
            Self::Complex(ancestor, Combinator::Descendant, subject) => {
                write!(f, "{ancestor} {subject}")
            }
            Self::Complex(ancestor, Combinator::Child, subject) => {
                write!(f, "{ancestor} > {subject}")
            }
        }
    }
}

/// Parse one selector: compounds joined by descendant (whitespace) or child
/// (`>`) combinators, with an optional `::part` on the subject. Sibling
/// combinators, functions, attributes and other CSS syntax for which the
/// retained element tree has no matcher are rejected.
pub fn parse_selector(source: &str) -> Result<Selector, String> {
    let source = source.trim();
    let mut input = ParserInput::new(source);
    let mut parser = Parser::new(&mut input);
    let mut ancestor: Option<(Selector, Combinator)> = None;
    let mut parts = Vec::new();
    // A combinator read since the last compound; the next simple selector
    // starts a new compound.
    let mut combinator: Option<Combinator> = None;

    // `next()` skips whitespace, which would read `.a .b` as the compound
    // `.a.b`; the descendant combinator must be seen.
    while let Ok(token) = parser.next_including_whitespace() {
        let token = token.clone();
        match token {
            Token::WhiteSpace(_) => {
                if !parts.is_empty() {
                    combinator.get_or_insert(Combinator::Descendant);
                }
                continue;
            }
            Token::Delim('>') => {
                if parts.is_empty() || combinator == Some(Combinator::Child) {
                    return Err(format!(
                        "selector `{source}` has a `>` without a compound on each side"
                    ));
                }
                combinator = Some(Combinator::Child);
                continue;
            }
            Token::Delim('+' | '~') => {
                return Err(format!(
                    "selector `{source}` uses a sibling combinator; MESH matches descendant \
                     (`.a .b`) and child (`.a > .b`) combinators only"
                ));
            }
            _ => {}
        }
        if let Some(next) = combinator.take() {
            let compound = finish_compound(std::mem::take(&mut parts))?;
            ancestor = Some((
                match ancestor.take() {
                    None => compound,
                    Some((left, link)) => {
                        Selector::Complex(Box::new(left), link, Box::new(compound))
                    }
                },
                next,
            ));
        }
        match token {
            Token::Delim('*') => parts.push(Selector::Universal),
            Token::Delim('.') => {
                let class = parser
                    .expect_ident_cloned()
                    .map_err(|error| format!("{error:?}"))?;
                parts.push(Selector::Class(class.to_string()));
            }
            Token::IDHash(id) => parts.push(Selector::Id(id.to_string())),
            Token::Colon => {
                let before_second_colon = parser.state();
                if matches!(parser.next_including_whitespace(), Ok(Token::Colon)) {
                    let name = parser
                        .expect_ident_cloned()
                        .map_err(|error| format!("{error:?}"))?
                        .to_string();
                    if parser.next_including_whitespace().is_ok() {
                        return Err(format!("::{name} must end the selector"));
                    }
                    let host = match parts.len() {
                        0 => return Err(format!("::{name} needs a host element selector")),
                        1 => parts.remove(0),
                        _ => Selector::Compound(parts),
                    };
                    return Ok(join_complex(
                        ancestor,
                        Selector::PseudoElement(Box::new(host), name),
                    ));
                }
                parser.reset(&before_second_colon);
                let state = parser
                    .expect_ident_cloned()
                    .map_err(|error| format!("{error:?}"))?;
                match parts.pop() {
                    Some(Selector::Tag(tag)) => {
                        parts.push(Selector::State(tag, state.to_string()));
                    }
                    Some(previous) => {
                        parts.push(previous);
                        parts.push(Selector::State("*".into(), state.to_string()));
                    }
                    None => parts.push(Selector::State("*".into(), state.to_string())),
                }
            }
            Token::Ident(tag) => parts.push(Selector::Tag(tag.to_string())),
            other => {
                return Err(format!(
                    "unsupported selector token {}",
                    other.to_css_string()
                ));
            }
        }
    }

    if combinator.is_some() {
        return Err(format!("selector `{source}` ends with a combinator"));
    }
    Ok(join_complex(ancestor, finish_compound(parts)?))
}

fn finish_compound(mut parts: Vec<Selector>) -> Result<Selector, String> {
    match parts.len() {
        0 => Err("empty selector".into()),
        1 => Ok(parts.remove(0)),
        _ => Ok(Selector::Compound(parts)),
    }
}

fn join_complex(ancestor: Option<(Selector, Combinator)>, subject: Selector) -> Selector {
    match ancestor {
        None => subject,
        Some((left, link)) => Selector::Complex(Box::new(left), link, Box::new(subject)),
    }
}

/// Classify a value that consists of one CSS custom-property reference. The
/// complete contents are retained so fallback recipes can be resolved later.
pub fn variable_reference(value: &str) -> Option<String> {
    let value = value.trim();
    let inner = value.strip_prefix("var(")?.strip_suffix(')')?;
    // `var(--a) 0 var(--a)` also starts with `var(` and ends with `)`; the
    // opening parenthesis must close only at the end.
    let mut depth = 0usize;
    for ch in inner.chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.checked_sub(1)?,
            _ => {}
        }
    }
    (depth == 0 && !inner.trim().is_empty()).then(|| inner.trim().to_string())
}

/// A style value that may reference local or theme CSS variables.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum StyleValue {
    /// A literal value: `#ff0000`, `16px`, `bold`.
    Literal(String),
    /// A variable reference: `var(--custom-prop)`.
    Var(String),
    /// A component-prop reference: `prop(name)`. Resolved against the per-instance
    /// prop value map (published under `prop_variable_key(name)`).
    Prop(String),
}

/// Rewrite every `url(...)` value in a parsed stylesheet so relative asset
/// paths are absolute, resolved against the declaring stylesheet's directory.
/// GTK's model: themes and modules ship images next to the CSS that names
/// them. Values that are not resolvable relative asset paths — absolute paths,
/// URL schemes, `data:` URIs, `..` escapes — pass through unchanged so the
/// painter's missing-asset diagnostics stay authoritative.
///
/// Only literal declarations are rewritten; `var(--token)` and `prop(...)`
/// references keep their resolution order (the variable's declaring
/// stylesheet wins, and a variable may be set per surface).
pub fn absolutize_stylesheet_urls(
    stylesheet: &Arc<Stylesheet>,
    asset_base: &Path,
) -> Arc<Stylesheet> {
    let mut owned = (**stylesheet).clone();
    absolutize_rule_urls(&mut owned.rules, asset_base);
    Arc::new(owned)
}

fn absolutize_rule_urls(rules: &mut [Rule], asset_base: &Path) {
    for rule in rules.iter_mut() {
        match rule {
            Rule::Style(style) => {
                absolutize_declarations(&mut style.declarations, asset_base);
            }
            Rule::Container(container) => {
                absolutize_rule_urls(&mut container.rules, asset_base);
            }
            Rule::Context(context) => {
                absolutize_rule_urls(&mut context.rules, asset_base);
            }
            Rule::Keyframes(keyframes) => {
                for stop in keyframes.stops.iter_mut() {
                    absolutize_declarations(&mut stop.declarations, asset_base);
                }
            }
            Rule::Custom(_) => {}
        }
    }
}

fn absolutize_declarations(declarations: &mut [Declaration], asset_base: &Path) {
    for declaration in declarations.iter_mut() {
        if matches!(
            declaration.classified,
            StyleValue::Var(_) | StyleValue::Prop(_)
        ) {
            continue;
        }
        for value in [&mut declaration.value, &mut declaration.raw_value] {
            absolutize_url_value(value, asset_base);
        }
    }
}

/// Rewrite `url(<path>)` occurrences inside one declaration value string.
/// Shell states and multiple backgrounds mean one declaration can name
/// several images.
fn absolutize_url_value(value: &mut String, asset_base: &Path) {
    let mut rewritten = value.clone();
    let mut search = 0;
    while let Some(open) = rewritten[search..].find("url(") {
        let open = open + search;
        let content_start = open + "url(".len();
        let Some(close_rel) = rewritten[content_start..].find(')') else {
            break;
        };
        let close = content_start + close_rel;
        let Some(resolved) =
            mesh_core_files::resolve_asset_url(asset_base, &rewritten[content_start..close])
        else {
            search = close;
            continue;
        };
        let resolved = resolved.to_string_lossy().into_owned();
        rewritten.replace_range(content_start..close, &resolved);
        search = content_start + resolved.len();
    }
    *value = rewritten;
}

/// Classify one lowered CSS value while preserving the shared theme variable
/// syntax. Embedded references remain literals and are resolved by the style
/// resolver after component props and inherited custom properties are known.
pub fn classify_style_value(value: &str) -> StyleValue {
    let value = value.trim();
    if let Some(name) = variable_reference(value) {
        StyleValue::Var(name)
    } else if let Some(name) = standalone_prop_reference(value) {
        StyleValue::Prop(name)
    } else {
        StyleValue::Literal(value.to_string())
    }
}

fn standalone_prop_reference(value: &str) -> Option<String> {
    let inner = value.strip_prefix("prop(")?.strip_suffix(')')?;
    if inner.contains('(') || inner.contains(')') {
        return None;
    }
    Some(inner.trim().to_string())
}

/// A byte range in the source passed to [`parse_stylesheet`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SourceSpan {
    pub start: usize,
    pub end: usize,
}

impl SourceSpan {
    fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

/// A source-located error produced while parsing or lowering restricted CSS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoweringError {
    pub message: String,
    pub span: SourceSpan,
}

impl std::fmt::Display for LoweringError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for LoweringError {}

/// The result of the shared restricted CSS lowering pass.
#[derive(Debug, Clone)]
pub struct Stylesheet {
    pub rules: Vec<Rule>,
}

/// One rule in a restricted stylesheet.
#[derive(Debug, Clone)]
pub enum Rule {
    Style(StyleRule),
    Container(ContainerRule),
    Keyframes(KeyframesRule),
    /// `@context (key: value) { … }`: rules that apply where the node's
    /// inherited context set satisfies the condition.
    Context(ContextRule),
    /// An at-rule not understood by the shared layer. Theme parsing uses this
    /// for its graph-scoped `@module` extension; components reject it.
    Custom(CustomRule),
}

#[derive(Debug, Clone)]
pub struct ContextRule {
    pub condition: crate::context::ContextCondition,
    pub rules: Vec<Rule>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct StyleRule {
    pub selectors: Vec<Selector>,
    pub declarations: Vec<Declaration>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct ContainerRule {
    pub query: ContainerQuery,
    pub rules: Vec<Rule>,
    pub span: SourceSpan,
}

#[derive(Debug, Clone)]
pub struct KeyframesRule {
    pub name: String,
    pub stops: Vec<KeyframeStop>,
    pub span: SourceSpan,
}

/// A shared keyframe stop, parameterized by declaration and easing lowering.
/// Theme recipes retain strings; component projections carry validated easing.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(bound(deserialize = "D: Deserialize<'de> + Default, E: Deserialize<'de>"))]
pub struct KeyframeStop<D = Vec<Declaration>, E = String> {
    pub offset: f32,
    #[serde(default)]
    pub declarations: D,
    #[serde(default)]
    pub easing: Option<E>,
}

#[derive(Debug, Clone)]
pub struct CustomRule {
    pub name: String,
    pub prelude: String,
    pub block: Option<String>,
    pub block_base: Option<usize>,
    pub span: SourceSpan,
}

/// An ordered declaration with shared reference classification and both
/// canonical and authored spelling for runtime-specific projections.
#[derive(Debug, Clone)]
pub struct Declaration {
    pub property: String,
    pub value: String,
    /// The authored value before lightningcss canonicalization. Runtime
    /// consumers normally use `value`; theme serialization uses this to keep
    /// token recipes and MESH-specific literals lossless.
    pub raw_value: String,
    pub classified: StyleValue,
    pub span: SourceSpan,
}

/// A simple container-size query supported by MESH.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ContainerQuery {
    pub min_width: Option<f32>,
    pub max_width: Option<f32>,
    pub min_height: Option<f32>,
    pub max_height: Option<f32>,
}

impl ContainerQuery {
    pub fn intersect(self, other: Self) -> Self {
        Self {
            min_width: match (self.min_width, other.min_width) {
                (Some(left), Some(right)) => Some(left.max(right)),
                (Some(value), None) | (None, Some(value)) => Some(value),
                (None, None) => None,
            },
            max_width: match (self.max_width, other.max_width) {
                (Some(left), Some(right)) => Some(left.min(right)),
                (Some(value), None) | (None, Some(value)) => Some(value),
                (None, None) => None,
            },
            min_height: match (self.min_height, other.min_height) {
                (Some(left), Some(right)) => Some(left.max(right)),
                (Some(value), None) | (None, Some(value)) => Some(value),
                (None, None) => None,
            },
            max_height: match (self.max_height, other.max_height) {
                (Some(left), Some(right)) => Some(left.min(right)),
                (Some(value), None) | (None, Some(value)) => Some(value),
                (None, None) => None,
            },
        }
    }
}

/// Maximum accepted source size for both component and theme CSS.
pub const MAX_STYLESHEET_BYTES: usize = 2 * 1024 * 1024;
const MAX_CSS_CACHE_BYTES: usize = 8 * 1024 * 1024;
const MAX_CSS_CACHE_ENTRIES: usize = 16;

struct CachedStylesheet {
    source: String,
    base: usize,
    stylesheet: Arc<Stylesheet>,
    bytes: usize,
}

#[derive(Default)]
struct StylesheetCache {
    entries: VecDeque<CachedStylesheet>,
    bytes: usize,
}

thread_local! {
    static STYLESHEETS: RefCell<StylesheetCache> = RefCell::default();
}

/// Parse restricted CSS once per source and absolute source offset. Successful
/// lowerings share immutable storage in a thread-local LRU bounded by retained
/// source/AST bytes and entry count. Errors are never retained.
pub fn parse_stylesheet(
    source: &str,
    source_base: usize,
) -> Result<Arc<Stylesheet>, LoweringError> {
    if source.len() > MAX_STYLESHEET_BYTES || source_base.checked_add(source.len()).is_none() {
        return Err(error(
            "CSS source exceeds byte or span budget",
            SourceSpan::new(source_base, source_base),
        ));
    }
    if let Some(hit) = STYLESHEETS.with(|cache| {
        let mut cache = cache.borrow_mut();
        let index = cache
            .entries
            .iter()
            .position(|entry| entry.base == source_base && entry.source == source)?;
        let entry = cache.entries.remove(index)?;
        let hit = entry.stylesheet.clone();
        cache.entries.push_back(entry);
        Some(hit)
    }) {
        return Ok(hit);
    }
    let stylesheet = Arc::new(parse_stylesheet_uncached(source, source_base)?);
    let bytes =
        source.len() + rules_bytes(&stylesheet.rules) + std::mem::size_of::<CachedStylesheet>();
    if bytes <= MAX_CSS_CACHE_BYTES {
        STYLESHEETS.with(|cache| {
            let mut cache = cache.borrow_mut();
            while cache.entries.len() >= MAX_CSS_CACHE_ENTRIES
                || cache.bytes + bytes > MAX_CSS_CACHE_BYTES
            {
                let entry = cache
                    .entries
                    .pop_front()
                    .expect("nonempty cache over budget");
                cache.bytes -= entry.bytes;
            }
            cache.bytes += bytes;
            cache.entries.push_back(CachedStylesheet {
                source: source.into(),
                base: source_base,
                stylesheet: stylesheet.clone(),
                bytes,
            });
        });
    }
    Ok(stylesheet)
}

fn declarations_bytes(declarations: &Vec<Declaration>) -> usize {
    declarations.capacity() * std::mem::size_of::<Declaration>() + declarations.iter().map(|d| {
        let (StyleValue::Literal(value) | StyleValue::Var(value) | StyleValue::Prop(value)) = &d.classified;
        d.property.capacity() + d.value.capacity() + d.raw_value.capacity() + value.capacity()
    }).sum::<usize>()
}

fn selector_bytes(selector: &Selector) -> usize {
    match selector {
        Selector::Tag(s) | Selector::Class(s) | Selector::Id(s) => s.capacity(),
        Selector::Module(_) => 0,
        Selector::State(tag, state) => tag.capacity() + state.capacity(),
        Selector::Compound(parts) => {
            parts.capacity() * std::mem::size_of::<Selector>()
                + parts.iter().map(selector_bytes).sum::<usize>()
        }
        Selector::Universal => 0,
        Selector::PseudoElement(host, name) => {
            std::mem::size_of::<Selector>() + selector_bytes(host) + name.capacity()
        }
        Selector::Complex(ancestor, _, subject) => {
            2 * std::mem::size_of::<Selector>() + selector_bytes(ancestor) + selector_bytes(subject)
        }
    }
}

fn rules_bytes(rules: &Vec<Rule>) -> usize {
    rules.capacity() * std::mem::size_of::<Rule>()
        + rules
            .iter()
            .map(|rule| match rule {
                Rule::Style(rule) => {
                    declarations_bytes(&rule.declarations)
                        + rule.selectors.capacity() * std::mem::size_of::<Selector>()
                        + rule.selectors.iter().map(selector_bytes).sum::<usize>()
                }
                Rule::Container(rule) => rules_bytes(&rule.rules),
                Rule::Context(rule) => rules_bytes(&rule.rules),
                Rule::Keyframes(rule) => {
                    rule.name.capacity()
                        + rule.stops.capacity() * std::mem::size_of::<KeyframeStop>()
                        + rule
                            .stops
                            .iter()
                            .map(|stop| {
                                declarations_bytes(&stop.declarations)
                                    + stop.easing.as_ref().map_or(0, String::capacity)
                            })
                            .sum::<usize>()
                }
                Rule::Custom(rule) => {
                    rule.name.capacity()
                        + rule.prelude.capacity()
                        + rule.block.as_ref().map_or(0, String::capacity)
                }
            })
            .sum::<usize>()
}

fn parse_stylesheet_uncached(
    source: &str,
    source_base: usize,
) -> Result<Stylesheet, LoweringError> {
    with_line_index(source, || parse_stylesheet_indexed(source, source_base))
}

fn parse_stylesheet_indexed(
    source: &str,
    source_base: usize,
) -> Result<Stylesheet, LoweringError> {
    validate_source_structure(source, source_base)?;
    let stylesheet = StyleSheet::parse(
        source,
        CssParserOptions {
            filename: "<style>".into(),
            error_recovery: false,
            ..CssParserOptions::default()
        },
    )
    .map_err(|error| map_lightning_error(error, source, source_base))?;

    let rules = lower_rules(&stylesheet.rules.0, source, source_base)?;
    Ok(Stylesheet { rules })
}

fn lower_rules(
    source_rules: &[LightningCssRule<'_>],
    source: &str,
    source_base: usize,
) -> Result<Vec<Rule>, LoweringError> {
    source_rules
        .iter()
        .map(|rule| match rule {
            LightningCssRule::Style(style_rule) => {
                lower_style_rule(style_rule, source, source_base)
            }
            LightningCssRule::Container(container_rule) => {
                let span = location_span(container_rule.loc, source, source_base);
                let Some(condition) = &container_rule.condition else {
                    return Err(error("container query is missing a condition", span));
                };
                Ok(Rule::Container(ContainerRule {
                    query: lower_container_condition(condition, source, source_base)?,
                    rules: lower_rules(&container_rule.rules.0, source, source_base)?,
                    span,
                }))
            }
            LightningCssRule::Keyframes(keyframes_rule) => {
                lower_keyframes_rule(keyframes_rule, source, source_base)
            }
            LightningCssRule::Ignored => Err(error(
                "ignored CSS rules are not supported",
                SourceSpan::new(source_base, source_base + source.len()),
            )),
            LightningCssRule::Unknown(unknown) => {
                let span = location_span(unknown.loc, source, source_base);
                let source_offset = line_column_to_offset(
                    source,
                    unknown.loc.line as usize,
                    unknown.loc.column as usize,
                );
                let name_end = source_offset
                    .saturating_add(1)
                    .saturating_add(unknown.name.len());
                let tail = &source[name_end.min(source.len())..];
                let open = tail.find('{').map(|offset| name_end + offset);
                let semicolon = tail.find(';').map(|offset| name_end + offset);
                let (prelude, block, block_base) = match (open, semicolon) {
                    (Some(open), Some(semicolon)) if semicolon < open => {
                        (source[name_end..semicolon].trim().to_string(), None, None)
                    }
                    (Some(open), _) => {
                        let close = find_matching_brace(source, open).ok_or_else(|| {
                            error("missing closing brace for custom at-rule", span)
                        })?;
                        (
                            source[name_end..open].trim().to_string(),
                            Some(source[open + 1..close].to_string()),
                            Some(source_base + open + 1),
                        )
                    }
                    _ => (String::new(), None, None),
                };
                if unknown.name.eq_ignore_ascii_case("context") {
                    let (Some(block), Some(block_base)) = (block, block_base) else {
                        return Err(error("@context is missing a block", span));
                    };
                    let condition = crate::context::ContextCondition::parse(&prelude)
                        .map_err(|message| error(message.to_string(), span))?;
                    return Ok(Rule::Context(ContextRule {
                        condition,
                        rules: parse_stylesheet(&block, block_base)?.rules.clone(),
                        span,
                    }));
                }
                Ok(Rule::Custom(CustomRule {
                    name: unknown.name.to_string(),
                    prelude,
                    block,
                    block_base,
                    span,
                }))
            }
            other => Err(error(
                format!("unsupported at-rule '{}'", css_rule_name(other)),
                rule_location(other, source, source_base),
            )),
        })
        .collect()
}

fn lower_style_rule(
    source_rule: &LightningStyleRule<'_>,
    source: &str,
    source_base: usize,
) -> Result<Rule, LoweringError> {
    let span = location_span(source_rule.loc, source, source_base);
    if !source_rule.rules.0.is_empty() {
        return Err(error("nested style rules are not supported", span));
    }

    let raw_declarations = raw_declarations_for_span(source, source_base, span);
    let declarations = lower_declarations(&source_rule.declarations, &raw_declarations, span)?;
    let selectors = source_rule
        .selectors
        .0
        .iter()
        .map(|selector| {
            let selector_source = selector
                .to_css_string(PrinterOptions::default())
                .map_err(|err| error(err.to_string(), span))?;
            parse_selector(&selector_source).map_err(|message| error(message, span))
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Rule::Style(StyleRule {
        selectors,
        declarations,
        span,
    }))
}

fn lower_keyframes_rule(
    source_rule: &lightningcss::rules::keyframes::KeyframesRule<'_>,
    source: &str,
    source_base: usize,
) -> Result<Rule, LoweringError> {
    let span = location_span(source_rule.loc, source, source_base);
    let name = match &source_rule.name {
        KeyframesName::Ident(ident) => ident.0.to_string(),
        KeyframesName::Custom(name) => name.to_string(),
    };
    let mut stops = Vec::new();
    let raw_blocks = raw_keyframe_blocks(source, source_base, span);

    for (keyframe_index, keyframe) in source_rule.keyframes.iter().enumerate() {
        let stop_span = span;
        let raw_declarations = raw_blocks
            .get(keyframe_index)
            .map(|(block, base)| split_raw_declarations(block.as_str(), *base))
            .unwrap_or_default();
        let declarations =
            lower_declarations(&keyframe.declarations, &raw_declarations, stop_span)?;
        if let Some(declaration) = declarations.iter().find(|declaration| {
            declaration.property != "animation-timing-function"
                && !is_transition_safe_keyframe_property(&declaration.property)
        }) {
            return Err(error(
                format!("unsupported keyframe property '{}'", declaration.property),
                declaration.span,
            ));
        }
        let easing = declarations
            .iter()
            .find(|declaration| declaration.property == "animation-timing-function")
            .map(|declaration| declaration.value.clone());
        let declarations = declarations
            .into_iter()
            .filter(|declaration| declaration.property != "animation-timing-function")
            .collect::<Vec<_>>();

        if declarations.is_empty() {
            continue;
        }
        for selector in &keyframe.selectors {
            stops.push(KeyframeStop {
                offset: lower_keyframe_selector(selector, stop_span)?,
                declarations: declarations.clone(),
                easing: easing.clone(),
            });
        }
    }

    if stops.is_empty() {
        return Err(error(
            format!("keyframes '{name}' has no supported animatable properties"),
            span,
        ));
    }
    stops.sort_by(|left, right| left.offset.total_cmp(&right.offset));
    Ok(Rule::Keyframes(KeyframesRule { name, stops, span }))
}

fn lower_declarations(
    source_block: &lightningcss::declaration::DeclarationBlock<'_>,
    raw_declarations: &[(String, String, SourceSpan)],
    span: SourceSpan,
) -> Result<Vec<Declaration>, LoweringError> {
    let mut raw_used = vec![false; raw_declarations.len()];
    source_block
        .declarations
        .iter()
        .chain(source_block.important_declarations.iter())
        .map(|property| {
            let property_name = property.property_id().name().to_string();
            let value = property
                .value_to_css_string(PrinterOptions::default())
                .map_err(|err| error(err.to_string(), span))?;
            let (raw_value, value_span) = raw_declarations
                .iter()
                .enumerate()
                .find(|(index, (name, _, _))| !raw_used[*index] && name == &property_name)
                .map(|(index, (_, value, value_span))| {
                    raw_used[index] = true;
                    (value.clone(), *value_span)
                })
                .unwrap_or_else(|| (value.clone(), span));
            Ok(Declaration {
                property: property_name,
                classified: classify_style_value(&value),
                value,
                raw_value,
                span: value_span,
            })
        })
        .collect()
}

fn lower_keyframe_selector(
    selector: &KeyframeSelector,
    span: SourceSpan,
) -> Result<f32, LoweringError> {
    match selector {
        KeyframeSelector::Percentage(value) => Ok(value.0.clamp(0.0, 1.0)),
        KeyframeSelector::From => Ok(0.0),
        KeyframeSelector::To => Ok(1.0),
        KeyframeSelector::TimelineRangePercentage(_) => Err(error(
            "timeline-range keyframe selectors are not supported",
            span,
        )),
    }
}

fn lower_container_condition(
    condition: &ContainerCondition<'_>,
    source: &str,
    source_base: usize,
) -> Result<ContainerQuery, LoweringError> {
    let span = SourceSpan::new(source_base, source_base + source.len());
    match condition {
        ContainerCondition::Feature(feature) => lower_container_feature(feature, span),
        ContainerCondition::Operation {
            operator: Operator::And,
            conditions,
        } => conditions
            .iter()
            .try_fold(ContainerQuery::default(), |query, condition| {
                Ok(query.intersect(lower_container_condition(condition, source, source_base)?))
            }),
        ContainerCondition::Operation {
            operator: Operator::Or,
            ..
        } => Err(error("container queries with 'or' are not supported", span)),
        ContainerCondition::Not(_) => {
            Err(error("negated container queries are not supported", span))
        }
        ContainerCondition::Style(_) => {
            Err(error("style container queries are not supported", span))
        }
        ContainerCondition::ScrollState(_) => Err(error(
            "scroll-state container queries are not supported",
            span,
        )),
        ContainerCondition::Unknown(_) => Err(error("unsupported container query condition", span)),
    }
}

fn lower_container_feature(
    feature: &ContainerSizeFeature<'_>,
    span: SourceSpan,
) -> Result<ContainerQuery, LoweringError> {
    match feature {
        LightningQueryFeature::Plain { name, value } => {
            let axis = container_feature_axis(name, span)?;
            let value = container_feature_length(value, span)?;
            let mut query = ContainerQuery::default();
            apply_container_bound(&mut query, axis, MediaFeatureComparison::Equal, value);
            Ok(query)
        }
        LightningQueryFeature::Range {
            name,
            operator,
            value,
        } => {
            let axis = container_feature_axis(name, span)?;
            let value = container_feature_length(value, span)?;
            let mut query = ContainerQuery::default();
            apply_container_bound(&mut query, axis, *operator, value);
            Ok(query)
        }
        LightningQueryFeature::Interval {
            name,
            start,
            start_operator,
            end,
            end_operator,
        } => {
            let axis = container_feature_axis(name, span)?;
            let start = container_feature_length(start, span)?;
            let end = container_feature_length(end, span)?;
            let mut query = ContainerQuery::default();
            apply_container_bound(&mut query, axis, invert_comparison(*start_operator), start);
            apply_container_bound(&mut query, axis, *end_operator, end);
            Ok(query)
        }
        LightningQueryFeature::Boolean { .. } => {
            Err(error("boolean container queries are not supported", span))
        }
    }
}

#[derive(Clone, Copy)]
enum ContainerAxis {
    Width,
    Height,
}

fn container_feature_axis(
    name: &MediaFeatureName<'_, ContainerSizeFeatureId>,
    span: SourceSpan,
) -> Result<ContainerAxis, LoweringError> {
    match name {
        MediaFeatureName::Standard(ContainerSizeFeatureId::Width)
        | MediaFeatureName::Standard(ContainerSizeFeatureId::InlineSize) => {
            Ok(ContainerAxis::Width)
        }
        MediaFeatureName::Standard(ContainerSizeFeatureId::Height)
        | MediaFeatureName::Standard(ContainerSizeFeatureId::BlockSize) => {
            Ok(ContainerAxis::Height)
        }
        MediaFeatureName::Standard(other) => Err(error(
            format!("unsupported container query property '{other:?}'"),
            span,
        )),
        MediaFeatureName::Custom(_) | MediaFeatureName::Unknown(_) => Err(error(
            "custom container query properties are not supported",
            span,
        )),
    }
}

fn container_feature_length(
    value: &MediaFeatureValue<'_>,
    span: SourceSpan,
) -> Result<f32, LoweringError> {
    match value {
        MediaFeatureValue::Length(length) => length
            .to_px()
            .ok_or_else(|| error("container query length must be convertible to px", span)),
        other => Err(error(
            format!("unsupported container query value '{other:?}'"),
            span,
        )),
    }
}

fn apply_container_bound(
    query: &mut ContainerQuery,
    axis: ContainerAxis,
    operator: MediaFeatureComparison,
    value: f32,
) {
    // Bounds are inclusive, so a strict comparison moves to the adjacent
    // representable length: `width > 100px` is `min-width: next_up(100)`.
    let (min, max) = match operator {
        MediaFeatureComparison::GreaterThan => (Some(value.next_up()), None),
        MediaFeatureComparison::GreaterThanEqual => (Some(value), None),
        MediaFeatureComparison::LessThan => (None, Some(value.next_down())),
        MediaFeatureComparison::LessThanEqual => (None, Some(value)),
        MediaFeatureComparison::Equal => (Some(value), Some(value)),
    };
    let (query_min, query_max) = match axis {
        ContainerAxis::Width => (&mut query.min_width, &mut query.max_width),
        ContainerAxis::Height => (&mut query.min_height, &mut query.max_height),
    };
    if let Some(value) = min {
        *query_min = Some(query_min.map_or(value, |current| current.max(value)));
    }
    if let Some(value) = max {
        *query_max = Some(query_max.map_or(value, |current| current.min(value)));
    }
}

fn invert_comparison(operator: MediaFeatureComparison) -> MediaFeatureComparison {
    match operator {
        MediaFeatureComparison::Equal => MediaFeatureComparison::Equal,
        MediaFeatureComparison::GreaterThan => MediaFeatureComparison::LessThan,
        MediaFeatureComparison::GreaterThanEqual => MediaFeatureComparison::LessThanEqual,
        MediaFeatureComparison::LessThan => MediaFeatureComparison::GreaterThan,
        MediaFeatureComparison::LessThanEqual => MediaFeatureComparison::GreaterThanEqual,
    }
}

/// Properties that the animation sampler can interpolate safely.
pub fn is_transition_safe_keyframe_property(property: &str) -> bool {
    matches!(
        property,
        "background"
            | "background-color"
            | "border-color"
            | "border-top-color"
            | "border-right-color"
            | "border-bottom-color"
            | "border-left-color"
            | "border-radius"
            | "border-top-left-radius"
            | "border-top-right-radius"
            | "border-bottom-right-radius"
            | "border-bottom-left-radius"
            | "border-width"
            | "border-top-width"
            | "border-right-width"
            | "border-bottom-width"
            | "border-left-width"
            | "color"
            | "opacity"
            | "width"
            | "height"
            | "min-width"
            | "max-width"
            | "min-height"
            | "max-height"
            | "padding"
            | "padding-top"
            | "padding-right"
            | "padding-bottom"
            | "padding-left"
            | "padding-x"
            | "padding-y"
            | "padding-inline"
            | "padding-block"
            | "margin"
            | "margin-top"
            | "margin-right"
            | "margin-bottom"
            | "margin-left"
            | "margin-x"
            | "margin-y"
            | "margin-inline"
            | "margin-block"
            | "transform"
            | "box-shadow"
            | "text-shadow"
            | "filter"
            | "backdrop-filter"
            | "font-size"
            | "letter-spacing"
            | "line-height"
            | "gap"
            | "gap-x"
            | "row-gap"
            | "column-gap"
            | "inset"
            | "top"
            | "right"
            | "bottom"
            | "left"
    )
}

fn error(message: impl Into<String>, span: SourceSpan) -> LoweringError {
    LoweringError {
        message: message.into(),
        span,
    }
}

fn map_lightning_error<T: std::fmt::Display>(
    err: lightningcss::error::Error<T>,
    source: &str,
    source_base: usize,
) -> LoweringError {
    let span = err
        .loc
        .map(|loc| {
            let offset = line_column_to_offset(source, loc.line as usize, loc.column as usize);
            SourceSpan::new(source_base + offset, source_base + offset + 1)
        })
        .unwrap_or_else(|| SourceSpan::new(source_base, source_base + source.len()));
    error(err.kind.to_string(), span)
}

fn map_location(line: u32, column: u32, source: &str, source_base: usize) -> SourceSpan {
    let offset = line_column_to_offset(source, line as usize, column as usize);
    SourceSpan::new(source_base + offset, source_base + offset.saturating_add(1))
}

fn location_span(
    location: lightningcss::rules::Location,
    source: &str,
    source_base: usize,
) -> SourceSpan {
    map_location(location.line, location.column, source, source_base)
}

fn rule_location(rule: &LightningCssRule<'_>, source: &str, source_base: usize) -> SourceSpan {
    match rule {
        LightningCssRule::Style(rule) => location_span(rule.loc, source, source_base),
        LightningCssRule::Container(rule) => location_span(rule.loc, source, source_base),
        LightningCssRule::Keyframes(rule) => location_span(rule.loc, source, source_base),
        LightningCssRule::Unknown(rule) => location_span(rule.loc, source, source_base),
        _ => SourceSpan::new(source_base, source_base + source.len()),
    }
}

fn css_rule_name(rule: &LightningCssRule<'_>) -> &'static str {
    match rule {
        LightningCssRule::Media(_) => "@media",
        LightningCssRule::Import(_) => "@import",
        LightningCssRule::Style(_) => "style",
        LightningCssRule::Keyframes(_) => "@keyframes",
        LightningCssRule::FontFace(_) => "@font-face",
        LightningCssRule::FontPaletteValues(_) => "@font-palette-values",
        LightningCssRule::FontFeatureValues(_) => "@font-feature-values",
        LightningCssRule::Page(_) => "@page",
        LightningCssRule::Supports(_) => "@supports",
        LightningCssRule::CounterStyle(_) => "@counter-style",
        LightningCssRule::Namespace(_) => "@namespace",
        LightningCssRule::MozDocument(_) => "@-moz-document",
        LightningCssRule::Nesting(_) => "@nest",
        LightningCssRule::NestedDeclarations(_) => "nested declarations",
        LightningCssRule::Viewport(_) => "@viewport",
        LightningCssRule::CustomMedia(_) => "@custom-media",
        LightningCssRule::LayerStatement(_) => "@layer",
        LightningCssRule::LayerBlock(_) => "@layer",
        LightningCssRule::Property(_) => "@property",
        LightningCssRule::Container(_) => "@container",
        LightningCssRule::Scope(_) => "@scope",
        LightningCssRule::StartingStyle(_) => "@starting-style",
        LightningCssRule::ViewTransition(_) => "@view-transition",
        LightningCssRule::Ignored => "ignored rule",
        LightningCssRule::Unknown(_) => "unknown at-rule",
        LightningCssRule::Custom(_) => "custom at-rule",
    }
}

thread_local! {
    /// Line starts of the stylesheet being lowered on this thread, with the
    /// address and length that identify it. Each rule maps its location to an
    /// offset; scanning from the start every time made lowering quadratic.
    static LINE_STARTS: RefCell<Option<(usize, usize, Vec<usize>)>> =
        const { RefCell::new(None) };
}

fn with_line_index<R>(source: &str, lower: impl FnOnce() -> R) -> R {
    struct Restore(Option<(usize, usize, Vec<usize>)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            LINE_STARTS.with(|starts| starts.replace(self.0.take()));
        }
    }
    let starts = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let _restore = Restore(LINE_STARTS.with(|current| {
        current.replace(Some((source.as_ptr() as usize, source.len(), starts)))
    }));
    lower()
}

/// The byte offset where zero-based `line` starts, or the last line's start
/// when `source` has fewer lines.
fn line_start(source: &str, line: usize) -> usize {
    let indexed = LINE_STARTS.with(|starts| {
        let starts = starts.borrow();
        let (address, len, starts) = starts.as_ref()?;
        (*address == source.as_ptr() as usize && *len == source.len())
            .then(|| starts.get(line).or(starts.last()).copied().unwrap_or(0))
    });
    if let Some(start) = indexed {
        return start;
    }
    let mut current_line = 0;
    let mut line_start = 0;
    for (offset, ch) in source.char_indices() {
        if current_line == line {
            break;
        }
        if ch == '\n' {
            current_line += 1;
            line_start = offset + 1;
        }
    }
    line_start
}

fn line_column_to_offset(source: &str, line: usize, column: usize) -> usize {
    let line_start = line_start(source, line);
    source[line_start..]
        .char_indices()
        .take_while(|(_, ch)| *ch != '\n')
        .take(column.saturating_sub(1))
        .last()
        .map_or(line_start, |(offset, ch)| {
            line_start + offset + ch.len_utf8()
        })
        .min(source.len())
}

pub(crate) fn validate_source_structure(
    source: &str,
    source_base: usize,
) -> Result<(), LoweringError> {
    let mut in_comment = false;
    let mut in_quote = None;
    let mut escaped = false;
    let mut last_close = None;
    let mut open_braces = Vec::new();
    let mut delimiter_depth = 0usize;
    let bytes = source.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if in_comment {
            if bytes[index] == b'*' && bytes.get(index + 1) == Some(&b'/') {
                in_comment = false;
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if let Some(quote) = in_quote {
            if escaped {
                escaped = false;
            } else if bytes[index] == b'\\' {
                escaped = true;
            } else if bytes[index] == quote {
                in_quote = None;
            }
            index += 1;
            continue;
        }
        if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'*') {
            in_comment = true;
            index += 2;
            continue;
        }
        if bytes[index] == b'\\' {
            index += 2;
            continue;
        }
        if matches!(bytes[index], b'{' | b'(' | b'[') {
            delimiter_depth += 1;
            if delimiter_depth > 64 {
                return Err(error(
                    "CSS nesting exceeds 64 levels",
                    SourceSpan::new(source_base + index, source_base + index + 1),
                ));
            }
        } else if matches!(bytes[index], b'}' | b')' | b']') {
            delimiter_depth = delimiter_depth.saturating_sub(1);
        }
        if bytes[index] == b'\'' || bytes[index] == b'"' {
            in_quote = Some(bytes[index]);
        } else if bytes[index] == b'{' {
            open_braces.push(index);
        } else if bytes[index] == b'}' {
            if open_braces.pop().is_none() {
                return Err(error(
                    "unexpected closing CSS brace",
                    SourceSpan::new(source_base + index, source_base + index + 1),
                ));
            }
            last_close = Some(index);
        }
        index += 1;
    }
    if in_comment {
        return Err(error(
            "unterminated CSS comment",
            SourceSpan::new(
                source_base + source.len().saturating_sub(2),
                source_base + source.len(),
            ),
        ));
    }
    if in_quote.is_some() {
        return Err(error(
            "unterminated CSS string",
            SourceSpan::new(
                source_base + source.len().saturating_sub(1),
                source_base + source.len(),
            ),
        ));
    }
    if let Some(open) = open_braces.last() {
        return Err(error(
            "missing closing CSS brace",
            SourceSpan::new(source_base + open, source_base + source.len()),
        ));
    }
    if let Some(close) = last_close {
        let tail = &source[close + 1..];
        let mut tail_without_comments = String::with_capacity(tail.len());
        let mut rest = tail;
        while let Some(start) = rest.find("/*") {
            tail_without_comments.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            let Some(end) = after.find("*/") else {
                break;
            };
            rest = &after[end + 2..];
        }
        tail_without_comments.push_str(rest);
        if !tail_without_comments.trim().is_empty() {
            return Err(error(
                format!(
                    "unexpected trailing CSS: '{}'",
                    tail_without_comments.trim()
                ),
                SourceSpan::new(source_base + close + 1, source_base + source.len()),
            ));
        }
    }
    Ok(())
}

fn raw_declarations_for_span(
    source: &str,
    source_base: usize,
    span: SourceSpan,
) -> Vec<(String, String, SourceSpan)> {
    let local_start = span.start.saturating_sub(source_base).min(source.len());
    let Some(open_offset) = source[local_start..].find('{') else {
        return Vec::new();
    };
    let open = local_start + open_offset;
    let Some(close) = find_matching_brace(source, open) else {
        return Vec::new();
    };
    split_raw_declarations(&source[open + 1..close], source_base + open + 1)
}

fn raw_keyframe_blocks(source: &str, source_base: usize, span: SourceSpan) -> Vec<(String, usize)> {
    let local_start = span.start.saturating_sub(source_base).min(source.len());
    let Some(open_offset) = source[local_start..].find('{') else {
        return Vec::new();
    };
    let open = local_start + open_offset;
    let Some(close) = find_matching_brace(source, open) else {
        return Vec::new();
    };
    let mut blocks = Vec::new();
    let mut cursor = open + 1;
    while cursor < close {
        let Some(relative_open) = source[cursor..close].find('{') else {
            break;
        };
        let nested_open = cursor + relative_open;
        let Some(nested_close) = find_matching_brace(source, nested_open) else {
            break;
        };
        if nested_close > close {
            break;
        }
        blocks.push((
            source[nested_open + 1..nested_close].to_string(),
            source_base + nested_open + 1,
        ));
        cursor = nested_close + 1;
    }
    blocks
}

fn split_raw_declarations(body: &str, source_base: usize) -> Vec<(String, String, SourceSpan)> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    let mut comment = false;
    let bytes = body.as_bytes();
    for index in 0..bytes.len() {
        let byte = bytes[index];
        if comment {
            if byte == b'*' && bytes.get(index + 1) == Some(&b'/') {
                comment = false;
            }
            continue;
        }
        if let Some(active_quote) = quote {
            if escaped {
                escaped = false;
                continue;
            }
            if byte == b'\\' {
                escaped = true;
                continue;
            }
            if byte == active_quote {
                quote = None;
            }
            continue;
        }
        if byte == b'/' && bytes.get(index + 1) == Some(&b'*') {
            comment = true;
            continue;
        }
        match byte {
            b'\'' | b'"' => quote = Some(byte),
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b';' if depth == 0 => {
                push_raw_declaration(&mut result, &body[start..index], source_base + start);
                start = index + 1;
            }
            _ => {}
        }
    }
    push_raw_declaration(&mut result, &body[start..], source_base + start);
    result
}

fn push_raw_declaration(
    result: &mut Vec<(String, String, SourceSpan)>,
    raw: &str,
    source_base: usize,
) {
    let raw = strip_css_comments(raw);
    let Some(colon) = raw.find(':') else {
        return;
    };
    let property = raw[..colon].trim();
    let value = raw[colon + 1..].trim();
    if !property.is_empty() && !value.is_empty() {
        let leading = raw[colon + 1..].len() - raw[colon + 1..].trim_start().len();
        let value_start = source_base + colon + 1 + leading;
        result.push((
            property.to_string(),
            value.to_string(),
            SourceSpan::new(value_start, value_start + value.len()),
        ));
    }
}

fn strip_css_comments(value: &str) -> String {
    let mut result = Vec::with_capacity(value.len());
    let bytes = value.as_bytes();
    let mut index = 0;
    let mut quote = None;
    let mut escaped = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if let Some(active_quote) = quote {
            result.push(byte);
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == active_quote {
                quote = None;
            }
            index += 1;
            continue;
        }
        if byte == b'\'' || byte == b'"' {
            quote = Some(byte);
            result.push(byte);
            index += 1;
        } else if byte == b'/' && bytes.get(index + 1) == Some(&b'*') {
            let comment_start = index;
            index += 2;
            while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/') {
                index += 1;
            }
            if index + 1 < bytes.len() {
                index += 2;
            }
            result.resize(result.len() + index - comment_start, b' ');
        } else {
            result.push(byte);
            index += 1;
        }
    }
    String::from_utf8(result).expect("comment stripping preserves UTF-8")
}

fn find_matching_brace(source: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote = None;
    let mut comment = false;
    let mut escaped = false;
    let bytes = source.as_bytes();
    let mut index = open;
    while index < bytes.len() {
        let byte = bytes[index];
        if comment {
            if byte == b'*' && bytes.get(index + 1) == Some(&b'/') {
                comment = false;
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if byte == b'/' && bytes.get(index + 1) == Some(&b'*') {
            comment = true;
            index += 2;
            continue;
        }
        if let Some(active_quote) = quote {
            if byte == b'\\' {
                escaped = true;
            } else if byte == active_quote {
                quote = None;
            }
            index += 1;
            continue;
        }
        if byte == b'\'' || byte == b'"' {
            quote = Some(byte);
        } else if byte == b'{' {
            depth += 1;
        } else if byte == b'}' {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(index);
            }
        }
        index += 1;
    }
    None
}

/// Parse a context-independent CSS color into sRGB bytes using the theme parser.
/// Context-dependent values such as `currentColor` cannot resolve here.
pub fn parse_color_rgba(value: &str) -> Option<[u8; 4]> {
    use lightningcss::{
        traits::Parse,
        values::color::{CssColor, RGBA},
    };
    let color = CssColor::parse_string(value.trim()).ok()?;
    let rgba = RGBA::try_from(&color).ok()?;
    Some([rgba.red, rgba.green, rgba.blue, rgba.alpha])
}

#[cfg(test)]
mod reuse_tests {
    use super::*;

    #[test]
    fn indexed_line_offsets_match_scanning() {
        let source = "a\n\nbé c\nlast";
        let cases = [(0, 1), (1, 1), (2, 1), (2, 3), (2, 9), (3, 2), (7, 1)];
        let scanned: Vec<_> = cases
            .iter()
            .map(|&(line, column)| line_column_to_offset(source, line, column))
            .collect();
        let indexed: Vec<_> = with_line_index(source, || {
            cases
                .iter()
                .map(|&(line, column)| line_column_to_offset(source, line, column))
                .collect()
        });
        assert_eq!(scanned, indexed);
        assert_eq!(indexed[3], 6);
    }

    fn container_query(condition: &str) -> ContainerQuery {
        let source = format!("@container ({condition}) {{ .a {{ color: red; }} }}");
        let sheet = parse_stylesheet(&source, 0).unwrap();
        let Rule::Container(rule) = &sheet.rules[0] else {
            panic!("expected a container rule");
        };
        rule.query
    }

    #[test]
    fn sibling_combinators_name_the_selector_and_the_fix() {
        for source in ["a + b { color: red; }", ".a ~ .b { color: red; }"] {
            let error = parse_stylesheet(source, 0).unwrap_err();
            assert!(
                error.message.contains("sibling combinator")
                    && error.message.contains("descendant"),
                "{source}: {}",
                error.message
            );
            assert_eq!(error.span.start, 0, "{source}");
        }
        assert!(parse_selector("button.primary:hover").is_ok());
    }

    #[test]
    fn descendant_and_child_combinators_parse_left_to_right() {
        let class = |name: &str| Selector::Class(name.into());
        assert_eq!(
            parse_selector(".a .b").unwrap(),
            Selector::Complex(Box::new(class("a")), Combinator::Descendant, Box::new(class("b")))
        );
        for source in [".a>.b", ".a > .b", ".a >.b", ".a  >  .b"] {
            assert_eq!(
                parse_selector(source).unwrap(),
                Selector::Complex(Box::new(class("a")), Combinator::Child, Box::new(class("b"))),
                "{source}"
            );
        }
        let chain = parse_selector(".a .b > button.c:hover").unwrap();
        let Selector::Complex(ancestor, Combinator::Child, subject) = &chain else {
            panic!("{chain:?}");
        };
        assert_eq!(
            **ancestor,
            Selector::Complex(Box::new(class("a")), Combinator::Descendant, Box::new(class("b")))
        );
        assert_eq!(
            **subject,
            Selector::Compound(vec![
                Selector::Tag("button".into()),
                class("c"),
                Selector::State("*".into(), "hover".into())
            ])
        );
        assert_eq!(chain.compounds().len(), 3);
        assert_eq!(chain.to_string(), ".a .b > button.c:hover");
        assert_eq!(
            parse_selector(".a :hover").unwrap().subject(),
            &Selector::State("*".into(), "hover".into())
        );
        let part = parse_selector(".card:hover slider::thumb").unwrap();
        assert!(matches!(part.subject(), Selector::PseudoElement(..)));
        for bad in ["> .a", ".a >", ".a > > .b", ".a ::thumb"] {
            assert!(parse_selector(bad).is_err(), "{bad}");
        }
        let sheet = parse_stylesheet(".a .b, .c > .d { color: red; }", 0).unwrap();
        let Rule::Style(rule) = &sheet.rules[0] else {
            panic!();
        };
        assert_eq!(rule.selectors.len(), 2);
        assert!(matches!(rule.selectors[1], Selector::Complex(_, Combinator::Child, _)));
    }

    #[test]
    fn strict_container_comparisons_exclude_the_threshold() {
        let strict_min = container_query("width > 100px").min_width.unwrap();
        assert!(strict_min > 100.0);
        assert_eq!(container_query("width >= 100px").min_width, Some(100.0));
        let strict_max = container_query("width < 100px").max_width.unwrap();
        assert!(strict_max < 100.0);
        assert_eq!(container_query("width <= 100px").max_width, Some(100.0));
        let interval = container_query("100px < width <= 200px");
        assert!(interval.min_width.unwrap() > 100.0);
        assert_eq!(interval.max_width, Some(200.0));
    }

    #[test]
    fn shared_lowering_reuses_exact_source_and_preserves_spans() {
        let source = ":root { --color-a: var(--color-b); } @keyframes fade { from { opacity: 0; } to { opacity: 1; } }";
        let first = parse_stylesheet(source, 10).unwrap();
        let second = parse_stylesheet(source, 10).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        let shifted = parse_stylesheet(source, 20).unwrap();
        assert!(!Arc::ptr_eq(&first, &shifted));
        let Rule::Style(rule) = &shifted.rules[0] else {
            panic!()
        };
        assert_eq!(rule.span.start, 20);
        assert_eq!(
            rule.declarations[0].classified,
            StyleValue::Var("--color-b".into())
        );
        assert!(parse_stylesheet("button {", 10).is_err());
        assert!(Arc::ptr_eq(&first, &parse_stylesheet(source, 10).unwrap()));
        assert!(parse_stylesheet(&" ".repeat(MAX_STYLESHEET_BYTES + 1), 0).is_err());
        assert!(parse_stylesheet("a{}", usize::MAX).is_err());
        assert!(parse_stylesheet(&format!("{}{}", "a{".repeat(65), "}".repeat(65)), 0).is_err());
    }

    #[test]
    fn css_lru_evicts_old_entries_without_flushing_hot_sources() {
        STYLESHEETS.with(|cache| *cache.borrow_mut() = StylesheetCache::default());
        let cold = parse_stylesheet("button { opacity: 0; }", 0).unwrap();
        let hot = parse_stylesheet("button { opacity: 1; }", 0).unwrap();
        for index in 0..MAX_CSS_CACHE_ENTRIES * 2 {
            parse_stylesheet(&format!(".item{index} {{ opacity: .5; }}"), 0).unwrap();
            assert!(Arc::ptr_eq(
                &hot,
                &parse_stylesheet("button { opacity: 1; }", 0).unwrap()
            ));
        }
        assert!(!Arc::ptr_eq(
            &cold,
            &parse_stylesheet("button { opacity: 0; }", 0).unwrap()
        ));
        STYLESHEETS.with(|cache| {
            let cache = cache.borrow();
            assert!(cache.entries.len() <= MAX_CSS_CACHE_ENTRIES);
            assert!(cache.bytes <= MAX_CSS_CACHE_BYTES);
        });
    }

    #[test]
    fn css_cache_enforces_retained_byte_budget_before_entry_limit() {
        STYLESHEETS.with(|cache| *cache.borrow_mut() = StylesheetCache::default());
        for index in 0..5 {
            let source = format!(".item{index} {{ --large: '{}'; }}", "x".repeat(512 * 1024));
            parse_stylesheet(&source, 0).unwrap();
        }
        STYLESHEETS.with(|cache| {
            let cache = cache.borrow();
            assert!(cache.entries.len() < 5);
            assert!(cache.bytes <= MAX_CSS_CACHE_BYTES);
        });
    }

    #[test]
    #[ignore = "release workload measurement"]
    fn css_reload_reuse_measurement() {
        use std::{hint::black_box, time::Instant};
        let mut sources = Vec::new();
        let themes =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../modules/themes");
        for mode in ["dark", "light"] {
            sources.push((
                format!("material-{mode}"),
                std::fs::read_to_string(themes.join("material").join(format!("{mode}.css")))
                    .unwrap(),
            ));
        }
        for name in [
            "catppuccin-mocha",
            "gruvbox-dark",
            "nord",
            "tokyo-night",
            "liquid-glass",
        ] {
            sources.push((
                name.into(),
                std::fs::read_to_string(themes.join(name).join("theme.css")).unwrap(),
            ));
        }
        for size in [1024, 10240, 102400] {
            let mut css = String::new();
            while css.len() < size {
                css.push_str(&format!(
                    ".item{} {{ color: var(--color-primary); padding: 8px; }}\n",
                    css.len()
                ));
            }
            sources.push((format!("synthetic-{size}"), css));
        }
        for (name, source) in sources {
            let iterations = 30;
            let mut uncached = Vec::new();
            let mut reused = Vec::new();
            for _ in 0..iterations {
                let start = Instant::now();
                black_box(parse_stylesheet_uncached(black_box(&source), 0).unwrap());
                uncached.push(start.elapsed().as_nanos());
            }
            let first = parse_stylesheet(&source, 0).unwrap();
            for _ in 0..iterations {
                let start = Instant::now();
                let hit = parse_stylesheet(black_box(&source), 0).unwrap();
                assert!(Arc::ptr_eq(&first, &hit));
                black_box(hit);
                reused.push(start.elapsed().as_nanos());
            }
            uncached.sort_unstable();
            reused.sort_unstable();
            eprintln!(
                "css {name}: bytes={} iterations={iterations} uncached_p50_ns={} uncached_p95_ns={} reused_p50_ns={} reused_p95_ns={} retained_bytes={} uncached_parses={iterations} reused_parses=0",
                source.len(),
                uncached[15],
                uncached[28],
                reused[15],
                reused[28],
                rules_bytes(&first.rules) + source.len()
            );
        }
    }
}
