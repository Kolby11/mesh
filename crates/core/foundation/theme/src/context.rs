//! Inherited context: a small set of enumerated facts every node carries
//! (`orientation`, `edge`, `form`, `density`, `glyphs`, `motion`, `content`).
//!
//! A set is interned to a [`ContextSetId`], so nodes compare and inherit one
//! integer. The vocabulary, defaults and fallback chains come from the token
//! contract's `context` section.

use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, OnceLock, RwLock};

/// The key whose value is derived from `form` and `density` unless written.
pub const CONTENT_KEY: &str = "content";

/// One key of the contract's `context` section.
#[derive(Debug, Clone, Deserialize)]
pub struct ContextKeySpec {
    #[serde(default)]
    pub since: Option<String>,
    pub values: Vec<String>,
    #[serde(default)]
    pub default: Option<String>,
    /// `value → next value` when a rule does not gate on the first.
    #[serde(default)]
    pub fallback: BTreeMap<String, String>,
    /// Writers may lead with a value the contract does not list.
    #[serde(default)]
    pub open: bool,
    /// `values` ascend; a value also satisfies every value below it.
    #[serde(default)]
    pub ordered: bool,
    #[serde(default)]
    pub derive: Option<ContextDerive>,
}

/// How a key's value follows from two other keys when nothing writes it.
#[derive(Debug, Clone, Deserialize)]
pub struct ContextDerive {
    pub from: [String; 2],
    #[serde(flatten)]
    pub rows: BTreeMap<String, BTreeMap<String, String>>,
}

/// The contract's context keys.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(transparent)]
pub struct ContextVocabulary {
    keys: BTreeMap<String, ContextKeySpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextError {
    UnknownKey(String),
    UnknownValue { key: String, value: String },
    Invalid(String),
}

impl ContextError {
    /// The stable diagnostic code for manifest and settings reports.
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnknownKey(_) => "unknown_context_key",
            Self::UnknownValue { .. } => "unknown_context_value",
            Self::Invalid(_) => "invalid_context",
        }
    }
}

impl fmt::Display for ContextError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownKey(key) => {
                let known = ContextVocabulary::shared()
                    .keys()
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(
                    formatter,
                    "unknown context key '{key}' (known keys: {known}; private keys are written '@scope/module.key')"
                )
            }
            Self::UnknownValue { key, value } => {
                let known = ContextVocabulary::shared()
                    .key(key)
                    .map(|spec| spec.values.join(", "))
                    .unwrap_or_default();
                write!(
                    formatter,
                    "unknown value '{value}' for context key '{key}' (expected one of: {known})"
                )
            }
            Self::Invalid(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ContextError {}

/// A key's resolved value: the value itself, then what it falls back to.
pub type ContextValueList = Arc<[Arc<str>]>;

fn value_list(values: impl IntoIterator<Item = impl AsRef<str>>) -> ContextValueList {
    let mut list: Vec<Arc<str>> = Vec::new();
    for value in values {
        let value = value.as_ref();
        if !list.iter().any(|existing| &**existing == value) {
            list.push(Arc::from(value));
        }
    }
    list.into()
}

/// Whether `key` is a module-private key (`@scope/module.key`), which the
/// contract does not validate.
pub fn is_private_context_key(key: &str) -> bool {
    key.strip_prefix('@')
        .and_then(|rest| rest.split_once('/'))
        .and_then(|(scope, rest)| rest.split_once('.').map(|(module, name)| (scope, module, name)))
        .is_some_and(|(scope, module, name)| {
            !scope.is_empty() && !module.is_empty() && !name.is_empty()
        })
}

impl ContextVocabulary {
    pub fn shared() -> &'static Self {
        &super::semantic_token_contract().context
    }

    pub fn key(&self, key: &str) -> Option<&ContextKeySpec> {
        self.keys.get(key)
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.keys.keys().map(String::as_str)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &ContextKeySpec)> {
        self.keys.iter().map(|(key, spec)| (key.as_str(), spec))
    }

    fn spec(&self, key: &str) -> Result<Option<&ContextKeySpec>, ContextError> {
        match self.keys.get(key) {
            Some(spec) => Ok(Some(spec)),
            None if is_private_context_key(key) => Ok(None),
            None => Err(ContextError::UnknownKey(key.to_string())),
        }
    }

    /// The list a contract value stands for: for an ordered key the value and
    /// everything below it, otherwise the value and its fallback chain.
    pub fn chain(&self, key: &str, value: &str) -> Result<ContextValueList, ContextError> {
        let Some(spec) = self.spec(key)? else {
            return Ok(value_list([value]));
        };
        let Some(position) = spec.values.iter().position(|known| known == value) else {
            return Err(ContextError::UnknownValue {
                key: key.to_string(),
                value: value.to_string(),
            });
        };
        if spec.ordered {
            return Ok(value_list(spec.values[..=position].iter().rev()));
        }
        let mut chain = vec![value];
        let mut current = value;
        while let Some(next) = spec.fallback.get(current) {
            if chain.contains(&next.as_str()) {
                break;
            }
            chain.push(next);
            current = next;
        }
        Ok(value_list(chain))
    }

    /// Validate a writer's list. Only an `open` key accepts values the
    /// contract does not know, and the list must end in one it does; that
    /// value's own chain is appended.
    pub fn resolve(&self, key: &str, values: &[&str]) -> Result<ContextValueList, ContextError> {
        let Some((last, leading)) = values.split_last() else {
            return Err(ContextError::Invalid(format!(
                "context key '{key}' needs at least one value"
            )));
        };
        let Some(spec) = self.spec(key)? else {
            return Ok(value_list(values));
        };
        for value in leading {
            if !spec.open && !spec.values.iter().any(|known| known == value) {
                return Err(ContextError::UnknownValue {
                    key: key.to_string(),
                    value: (*value).to_string(),
                });
            }
        }
        let tail = self.chain(key, last)?;
        Ok(value_list(
            leading
                .iter()
                .copied()
                .chain(tail.iter().map(|value| &**value)),
        ))
    }

    fn default_list(&self, key: &str) -> Option<ContextValueList> {
        let spec = self.keys.get(key)?;
        let default = spec.default.as_deref()?;
        self.chain(key, default).ok()
    }
}

/// Replacement rows for the derived `content` budget, keyed `form/density`,
/// or `form` alone to cover every density of that form.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ContentRows(BTreeMap<String, String>);

impl ContentRows {
    fn tier(&self, form: &str, density: &str) -> Option<&str> {
        self.0
            .get(&format!("{form}/{density}"))
            .or_else(|| self.0.get(form))
            .map(String::as_str)
    }
}

/// What one writer says about one key.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ContextWrite {
    Values(Vec<String>),
    /// `content` only: replace rows of the derivation table.
    Rows(ContentRows),
}

/// Validated context writes from one writer, or several layered in order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ContextWrites(BTreeMap<String, ContextWrite>);

impl ContextWrites {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Write one key. `values` is the value, or a list ending in a contract
    /// value.
    pub fn set(&mut self, key: &str, values: &[&str]) -> Result<(), ContextError> {
        let list = ContextVocabulary::shared().resolve(key, values)?;
        self.0.insert(
            key.to_string(),
            ContextWrite::Values(list.iter().map(|value| value.to_string()).collect()),
        );
        Ok(())
    }

    /// The first value written for `key`, if this writer wrote it.
    pub fn value(&self, key: &str) -> Option<&str> {
        match self.0.get(key)? {
            ContextWrite::Values(values) => values.first().map(String::as_str),
            ContextWrite::Rows(_) => None,
        }
    }

    /// Lay `over` on top: its keys win; `content` rows merge row by row.
    pub fn layer(&mut self, over: &Self) {
        for (key, write) in &over.0 {
            match (self.0.get_mut(key), write) {
                (Some(ContextWrite::Rows(base)), ContextWrite::Rows(rows)) => {
                    base.0
                        .extend(rows.0.iter().map(|(row, tier)| (row.clone(), tier.clone())));
                }
                _ => {
                    self.0.insert(key.clone(), write.clone());
                }
            }
        }
    }

    /// Parse a manifest or settings `context` object: each key holds a value,
    /// a list, or for `content` an object of table rows. Invalid entries are
    /// skipped and reported.
    pub fn from_json(value: &serde_json::Value) -> (Self, Vec<ContextError>) {
        let mut writes = Self::default();
        let mut errors = Vec::new();
        let Some(object) = value.as_object() else {
            if !value.is_null() {
                errors.push(ContextError::Invalid(
                    "context must be an object of key → value".into(),
                ));
            }
            return (writes, errors);
        };
        for (key, value) in object {
            let result = match value {
                serde_json::Value::String(value) => writes.set(key, &[value.as_str()]),
                serde_json::Value::Array(items) => {
                    match items
                        .iter()
                        .map(serde_json::Value::as_str)
                        .collect::<Option<Vec<_>>>()
                    {
                        Some(values) => writes.set(key, &values),
                        None => Err(ContextError::Invalid(format!(
                            "context key '{key}' takes a list of strings"
                        ))),
                    }
                }
                serde_json::Value::Object(rows) if key == CONTENT_KEY => {
                    parse_content_rows(rows).map(|rows| {
                        writes.0.insert(key.clone(), ContextWrite::Rows(rows));
                    })
                }
                _ => Err(ContextError::Invalid(format!(
                    "context key '{key}' takes a value or a list of values"
                ))),
            };
            if let Err(error) = result {
                errors.push(error);
            }
        }
        (writes, errors)
    }

    pub fn intern(&self) -> ContextWritesId {
        if self.is_empty() {
            return ContextWritesId::NONE;
        }
        let mut interner = interner().write().unwrap_or_else(|error| error.into_inner());
        if let Some(id) = interner.writes_ids.get(self) {
            return *id;
        }
        let id = ContextWritesId(interner.writes.len() as u32);
        interner.writes.push(Arc::new(self.clone()));
        interner.writes_ids.insert(self.clone(), id);
        id
    }
}

fn parse_content_rows(
    rows: &serde_json::Map<String, serde_json::Value>,
) -> Result<ContentRows, ContextError> {
    let vocabulary = ContextVocabulary::shared();
    let derive = vocabulary
        .key(CONTENT_KEY)
        .and_then(|spec| spec.derive.as_ref())
        .ok_or_else(|| ContextError::Invalid("the contract derives no content budget".into()))?;
    let [form_key, density_key] = &derive.from;
    let mut parsed = ContentRows::default();
    for (form, value) in rows {
        vocabulary.chain(form_key, form)?;
        match value {
            serde_json::Value::String(tier) => {
                vocabulary.chain(CONTENT_KEY, tier)?;
                parsed.0.insert(form.clone(), tier.clone());
            }
            serde_json::Value::Object(densities) => {
                for (density, tier) in densities {
                    vocabulary.chain(density_key, density)?;
                    let tier = tier.as_str().ok_or_else(|| {
                        ContextError::Invalid(format!(
                            "content row '{form}.{density}' takes a tier name"
                        ))
                    })?;
                    vocabulary.chain(CONTENT_KEY, tier)?;
                    parsed
                        .0
                        .insert(format!("{form}/{density}"), tier.to_string());
                }
            }
            _ => {
                return Err(ContextError::Invalid(format!(
                    "content row '{form}' takes a tier or an object of density → tier"
                )));
            }
        }
    }
    Ok(parsed)
}

/// A node's resolved context. Obtain one from a [`ContextSetId`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ContextSet {
    written: BTreeMap<String, ContextValueList>,
    content_rows: ContentRows,
    /// The `content` list, derived when unwritten.
    content: Option<ContextValueList>,
}

impl ContextSet {
    /// The ordered values of `key`: what was written, else the contract
    /// default. Empty for a private key nothing wrote.
    pub fn values(&self, key: &str) -> ContextValueList {
        if key == CONTENT_KEY
            && let Some(content) = &self.content
        {
            return content.clone();
        }
        if let Some(written) = self.written.get(key) {
            return written.clone();
        }
        defaults()
            .get(key)
            .cloned()
            .unwrap_or_else(|| Arc::from([]))
    }

    /// The effective (first) value of `key`.
    pub fn value(&self, key: &str) -> Option<Arc<str>> {
        self.values(key).first().cloned()
    }

    pub fn has(&self, key: &str, value: &str) -> bool {
        self.values(key).iter().any(|candidate| &**candidate == value)
    }

    fn with(&self, writes: &ContextWrites) -> Self {
        let mut next = self.clone();
        for (key, write) in &writes.0 {
            match write {
                ContextWrite::Values(values) => {
                    next.written
                        .insert(key.clone(), value_list(values.iter()));
                }
                ContextWrite::Rows(rows) => {
                    next.content_rows
                        .0
                        .extend(rows.0.iter().map(|(row, tier)| (row.clone(), tier.clone())));
                }
            }
        }
        next.content = next.derive_content();
        next
    }

    fn derive_content(&self) -> Option<ContextValueList> {
        if self.written.contains_key(CONTENT_KEY) {
            return None;
        }
        let vocabulary = ContextVocabulary::shared();
        let derive = vocabulary.key(CONTENT_KEY)?.derive.as_ref()?;
        let [form_key, density_key] = &derive.from;
        // An open or private leading value has no row; the first value the
        // table knows decides.
        let forms = self.values(form_key);
        let densities = self.values(density_key);
        let form = forms.iter().find(|form| derive.rows.contains_key(&***form))?;
        let row = &derive.rows[&**form];
        let density = densities.iter().find(|density| row.contains_key(&***density))?;
        let tier = self
            .content_rows
            .tier(form, density)
            .unwrap_or(row[&**density].as_str());
        vocabulary.chain(CONTENT_KEY, tier).ok()
    }
}

fn defaults() -> &'static HashMap<String, ContextValueList> {
    static DEFAULTS: OnceLock<HashMap<String, ContextValueList>> = OnceLock::new();
    DEFAULTS.get_or_init(|| {
        let vocabulary = ContextVocabulary::shared();
        vocabulary
            .keys()
            .filter_map(|key| Some((key.to_string(), vocabulary.default_list(key)?)))
            .collect()
    })
}

/// An interned [`ContextSet`]. [`ContextSetId::DEFAULT`] is the contract's
/// defaults with nothing written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct ContextSetId(u32);

/// Interned [`ContextWrites`]; [`ContextWritesId::NONE`] writes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct ContextWritesId(u32);

impl ContextWritesId {
    pub const NONE: Self = Self(0);

    pub fn is_none(self) -> bool {
        self == Self::NONE
    }

    pub fn get(self) -> Arc<ContextWrites> {
        let interner = interner().read().unwrap_or_else(|error| error.into_inner());
        interner.writes[self.0 as usize].clone()
    }
}

struct Interner {
    sets: Vec<Arc<ContextSet>>,
    set_ids: HashMap<Arc<ContextSet>, ContextSetId>,
    writes: Vec<Arc<ContextWrites>>,
    writes_ids: HashMap<ContextWrites, ContextWritesId>,
    derived: HashMap<(ContextSetId, ContextWritesId), ContextSetId>,
    conditions: Vec<Arc<[(Arc<str>, Arc<str>)]>>,
    condition_ids: HashMap<Arc<[(Arc<str>, Arc<str>)]>, u32>,
}

fn interner() -> &'static RwLock<Interner> {
    static INTERNER: OnceLock<RwLock<Interner>> = OnceLock::new();
    INTERNER.get_or_init(|| {
        let mut default = ContextSet::default();
        default.content = default.derive_content();
        let default = Arc::new(default);
        RwLock::new(Interner {
            sets: vec![default.clone()],
            set_ids: HashMap::from([(default, ContextSetId::DEFAULT)]),
            writes: vec![Arc::new(ContextWrites::default())],
            writes_ids: HashMap::new(),
            derived: HashMap::new(),
            conditions: Vec::new(),
            condition_ids: HashMap::new(),
        })
    })
}

impl ContextSetId {
    pub const DEFAULT: Self = Self(0);

    pub fn get(self) -> Arc<ContextSet> {
        let interner = interner().read().unwrap_or_else(|error| error.into_inner());
        interner.sets[self.0 as usize].clone()
    }

    /// The set a node has when its parent has `self` and it writes `writes`.
    pub fn derive(self, writes: ContextWritesId) -> Self {
        if writes.is_none() {
            return self;
        }
        {
            let interner = interner().read().unwrap_or_else(|error| error.into_inner());
            if let Some(id) = interner.derived.get(&(self, writes)) {
                return *id;
            }
        }
        let mut interner = interner().write().unwrap_or_else(|error| error.into_inner());
        let next = interner.sets[self.0 as usize].with(&interner.writes[writes.0 as usize]);
        let id = match interner.set_ids.get(&next) {
            Some(id) => *id,
            None => {
                let id = Self(interner.sets.len() as u32);
                let next = Arc::new(next);
                interner.sets.push(next.clone());
                interner.set_ids.insert(next, id);
                id
            }
        };
        interner.derived.insert((self, writes), id);
        id
    }

    /// [`Self::derive`] for writes that are not interned yet.
    pub fn with(self, writes: &ContextWrites) -> Self {
        self.derive(writes.intern())
    }

    /// Whether content tagged `tier` fits this set's `content` budget.
    /// Unknown tiers are shown.
    pub fn shows_priority(self, tier: &str) -> bool {
        if tier == "essential" {
            return true;
        }
        let known = ContextVocabulary::shared()
            .key(CONTENT_KEY)
            .is_some_and(|spec| spec.values.iter().any(|value| value == tier));
        !known || self.get().has(CONTENT_KEY, tier)
    }
}

/// The condition of an `@context (key: value) and (key: value)` rule.
#[derive(Debug, Clone)]
pub struct ContextCondition {
    id: u32,
    terms: Arc<[(Arc<str>, Arc<str>)]>,
}

impl PartialEq for ContextCondition {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for ContextCondition {}

impl std::hash::Hash for ContextCondition {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

thread_local! {
    static CONDITION_MATCHES: RefCell<HashMap<(u32, ContextSetId), bool>> =
        RefCell::new(HashMap::new());
}

impl ContextCondition {
    /// Build a condition from validated terms. Every term must hold.
    pub fn new(
        terms: impl IntoIterator<Item = (String, String)>,
    ) -> Result<Self, ContextError> {
        let vocabulary = ContextVocabulary::shared();
        let mut checked: Vec<(Arc<str>, Arc<str>)> = Vec::new();
        for (key, value) in terms {
            if let Some(spec) = vocabulary.spec(&key)?
                && !spec.open
                && !spec.values.iter().any(|known| *known == value)
            {
                return Err(ContextError::UnknownValue { key, value });
            }
            let term = (Arc::from(key), Arc::from(value));
            if !checked.contains(&term) {
                checked.push(term);
            }
        }
        if checked.is_empty() {
            return Err(ContextError::Invalid(
                "@context needs a condition such as (orientation: vertical)".into(),
            ));
        }
        checked.sort();
        Ok(Self::interned(checked.into()))
    }

    fn interned(terms: Arc<[(Arc<str>, Arc<str>)]>) -> Self {
        let mut interner = interner().write().unwrap_or_else(|error| error.into_inner());
        let id = match interner.condition_ids.get(&terms) {
            Some(id) => *id,
            None => {
                let id = interner.conditions.len() as u32;
                interner.conditions.push(terms.clone());
                interner.condition_ids.insert(terms.clone(), id);
                id
            }
        };
        Self { id, terms }
    }

    /// Parse an at-rule prelude: `(key: value)` terms joined by `and`.
    pub fn parse(prelude: &str) -> Result<Self, ContextError> {
        let invalid = |message: String| ContextError::Invalid(message);
        let mut terms = Vec::new();
        let mut rest = prelude.trim();
        loop {
            let Some(inner) = rest.strip_prefix('(') else {
                let word = rest.split_whitespace().next().unwrap_or_default();
                return Err(invalid(if word == "not" {
                    "@context does not support 'not'".into()
                } else {
                    format!("@context expects '(key: value)', found '{rest}'")
                }));
            };
            let Some(close) = inner.find(')') else {
                return Err(invalid(format!(
                    "@context condition '{prelude}' is missing a closing parenthesis"
                )));
            };
            let term = &inner[..close];
            let Some((key, value)) = term.split_once(':') else {
                return Err(invalid(format!(
                    "@context term '({term})' must be written '(key: value)'"
                )));
            };
            let (key, value) = (key.trim(), value.trim());
            if key.is_empty() || value.is_empty() || value.contains(char::is_whitespace) {
                return Err(invalid(format!(
                    "@context term '({term})' must be written '(key: value)'"
                )));
            }
            terms.push((key.to_string(), value.to_string()));
            rest = inner[close + 1..].trim_start();
            if rest.is_empty() {
                break;
            }
            let Some(next) = rest.strip_prefix("and").filter(|next| {
                next.starts_with(char::is_whitespace) || next.starts_with('(')
            }) else {
                let word = rest.split_whitespace().next().unwrap_or_default();
                return Err(invalid(if word == "or" {
                    "@context does not support 'or'; write one rule per alternative".into()
                } else {
                    format!("@context terms are joined by 'and', found '{word}'")
                }));
            };
            rest = next.trim_start();
        }
        Self::new(terms)
    }

    pub fn terms(&self) -> impl Iterator<Item = (&str, &str)> {
        self.terms.iter().map(|(key, value)| (&**key, &**value))
    }

    /// Both conditions at once, as nesting one `@context` in another means.
    pub fn intersect(&self, other: &Self) -> Self {
        let mut terms = self.terms.to_vec();
        for term in other.terms.iter() {
            if !terms.contains(term) {
                terms.push(term.clone());
            }
        }
        terms.sort();
        Self::interned(terms.into())
    }

    pub fn matches_set(&self, set: &ContextSet) -> bool {
        self.terms.iter().all(|(key, value)| set.has(key, value))
    }

    /// Whether the set `id` satisfies every term. Each `(condition, set)`
    /// pair is evaluated once per thread.
    pub fn matches(&self, id: ContextSetId) -> bool {
        CONDITION_MATCHES.with(|cache| {
            if let Some(result) = cache.borrow().get(&(self.id, id)) {
                return *result;
            }
            let result = self.matches_set(&id.get());
            cache.borrow_mut().insert((self.id, id), result);
            result
        })
    }
}

impl fmt::Display for ContextCondition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, (key, value)) in self.terms.iter().enumerate() {
            if index > 0 {
                formatter.write_str(" and ")?;
            }
            write!(formatter, "({key}: {value})")?;
        }
        Ok(())
    }
}

impl Serialize for ContextCondition {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.terms
            .iter()
            .map(|(key, value)| (&**key, &**value))
            .collect::<Vec<_>>()
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ContextCondition {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let terms = Vec::<(String, String)>::deserialize(deserializer)?;
        Self::new(terms).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writes(json: serde_json::Value) -> ContextWrites {
        let (writes, errors) = ContextWrites::from_json(&json);
        assert_eq!(errors, Vec::new());
        writes
    }

    fn list(set: &ContextSet, key: &str) -> Vec<String> {
        set.values(key).iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn default_set_holds_contract_defaults_and_derived_content() {
        let set = ContextSetId::DEFAULT.get();
        assert_eq!(list(&set, "orientation"), ["horizontal"]);
        assert_eq!(list(&set, "edge"), ["none"]);
        assert_eq!(list(&set, "motion"), ["full"]);
        assert_eq!(list(&set, "content"), ["useful", "essential"]);
        assert!(list(&set, "@alice/lang.phosphor").is_empty());
    }

    #[test]
    fn written_values_carry_their_fallback_chain() {
        let set = ContextSetId::DEFAULT
            .with(&writes(serde_json::json!({ "form": "glyph", "motion": "reduced" })))
            .get();
        assert_eq!(list(&set, "form"), ["glyph", "compact", "regular"]);
        assert_eq!(list(&set, "motion"), ["reduced", "none"]);
        assert_eq!(list(&set, "content"), ["essential"]);
    }

    #[test]
    fn open_keys_accept_a_leading_unknown_value() {
        let set = ContextSetId::DEFAULT
            .with(&writes(serde_json::json!({ "glyphs": ["ascii", "label"] })))
            .get();
        assert_eq!(list(&set, "glyphs"), ["ascii", "label"]);

        let (_, errors) = ContextWrites::from_json(&serde_json::json!({
            "glyphs": ["label", "ascii"],
            "density": ["cosy", "compact"],
            "weather": "rain"
        }));
        assert_eq!(
            errors.iter().map(ContextError::code).collect::<Vec<_>>(),
            ["unknown_context_value", "unknown_context_value", "unknown_context_key"]
        );
    }

    #[test]
    fn content_derives_from_form_and_density_until_written() {
        let spacious = ContextSetId::DEFAULT.with(&writes(serde_json::json!({ "density": "spacious" })));
        assert_eq!(list(&spacious.get(), "content"), ["detail", "useful", "essential"]);
        let compact = spacious.with(&writes(serde_json::json!({ "form": "compact" })));
        assert_eq!(list(&compact.get(), "content"), ["useful", "essential"]);
        let pinned = compact.with(&writes(serde_json::json!({ "content": "essential" })));
        assert_eq!(list(&pinned.get(), "content"), ["essential"]);
        let still_pinned = pinned.with(&writes(serde_json::json!({ "form": "expanded" })));
        assert_eq!(list(&still_pinned.get(), "content"), ["essential"]);
    }

    #[test]
    fn a_language_replaces_rows_of_the_content_table() {
        let every_density = ContextSetId::DEFAULT.with(&writes(serde_json::json!({
            "content": { "compact": "useful", "regular": { "regular": "detail" } }
        })));
        assert_eq!(list(&every_density.get(), "content"), ["detail", "useful", "essential"]);
        let compact = every_density.with(&writes(serde_json::json!({
            "form": "compact", "density": "compact"
        })));
        assert_eq!(list(&compact.get(), "content"), ["useful", "essential"]);
    }

    #[test]
    fn identical_sets_share_an_id() {
        let first = ContextSetId::DEFAULT.with(&writes(serde_json::json!({ "edge": "left" })));
        let second = ContextSetId::DEFAULT
            .with(&writes(serde_json::json!({ "edge": "right" })))
            .with(&writes(serde_json::json!({ "edge": "left" })));
        assert_eq!(first, second);
        assert_ne!(first, ContextSetId::DEFAULT);
        assert_eq!(first.derive(ContextWritesId::NONE), first);
        let restated = ContextSetId::DEFAULT.with(&writes(serde_json::json!({ "edge": "none" })));
        assert_eq!(list(&restated.get(), "edge"), ["none"]);
    }

    #[test]
    fn conditions_match_anywhere_in_a_value_list() {
        let glyph = ContextSetId::DEFAULT.with(&writes(serde_json::json!({
            "form": "glyph", "density": "compact", "@alice/lang.phosphor": "amber"
        })));
        assert!(ContextCondition::parse("(form: compact)").unwrap().matches(glyph));
        assert!(
            ContextCondition::parse("(form: glyph) and (density: compact)")
                .unwrap()
                .matches(glyph)
        );
        assert!(!ContextCondition::parse("(form: expanded)").unwrap().matches(glyph));
        assert!(
            ContextCondition::parse("(@alice/lang.phosphor: amber)")
                .unwrap()
                .matches(glyph)
        );
        let useful = ContextCondition::parse("(content: useful)").unwrap();
        assert!(!useful.matches(glyph));
        assert!(useful.matches(ContextSetId::DEFAULT));
        assert!(useful.matches(
            ContextSetId::DEFAULT.with(&writes(serde_json::json!({ "content": "detail" })))
        ));
    }

    #[test]
    fn conditions_reject_what_the_grammar_leaves_out() {
        for (prelude, expected) in [
            ("(form: glyph) or (form: compact)", "does not support 'or'"),
            ("not (form: glyph)", "does not support 'not'"),
            ("(form: glyph", "missing a closing parenthesis"),
            ("(form)", "must be written '(key: value)'"),
            ("(shape: round)", "unknown context key 'shape'"),
            ("(density: cosy)", "unknown value 'cosy'"),
            ("", "expects '(key: value)'"),
        ] {
            let error = ContextCondition::parse(prelude).unwrap_err().to_string();
            assert!(error.contains(expected), "{prelude}: {error}");
        }
        assert!(ContextCondition::parse("(glyphs: ascii)").is_ok());
    }

    #[test]
    fn nested_conditions_intersect() {
        let outer = ContextCondition::parse("(orientation: vertical)").unwrap();
        let inner = ContextCondition::parse("(density: compact)").unwrap();
        let both = outer.intersect(&inner);
        assert_eq!(
            both,
            ContextCondition::parse("(density: compact) and (orientation: vertical)").unwrap()
        );
        let vertical = ContextSetId::DEFAULT.with(&writes(serde_json::json!({ "orientation": "vertical" })));
        assert!(outer.matches(vertical));
        assert!(!both.matches(vertical));
    }

    #[test]
    fn priority_follows_the_content_budget() {
        let glyph = ContextSetId::DEFAULT.with(&writes(serde_json::json!({ "form": "glyph" })));
        assert!(glyph.shows_priority("essential"));
        assert!(!glyph.shows_priority("useful"));
        assert!(ContextSetId::DEFAULT.shows_priority("useful"));
        assert!(!ContextSetId::DEFAULT.shows_priority("detail"));
    }
}
