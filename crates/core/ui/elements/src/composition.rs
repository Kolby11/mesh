//! Typed protocol helpers for compiler-to-shell component composition.
//!
//! Handler targets, component values, and binding metadata cross the widget-tree
//! boundary as typed values. The legacy serialized handler form is accepted
//! only when converting externally supplied runtime values.

use crate::AttributeMap;
use std::ops::Deref;

/// Opaque, lifetime-owned function value supplied by a script runtime.
#[derive(Clone)]
pub struct CallbackHandle {
    id: u64,
    value: std::sync::Arc<dyn std::any::Any + Send + Sync>,
}

impl CallbackHandle {
    pub fn new<T: std::any::Any + Send + Sync>(id: u64, value: std::sync::Arc<T>) -> Self {
        Self { id, value }
    }
    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn downcast_ref<T: std::any::Any>(&self) -> Option<&T> {
        self.value.downcast_ref()
    }
}
impl std::fmt::Debug for CallbackHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("CallbackHandle")
            .field(&self.id)
            .finish()
    }
}
impl PartialEq for CallbackHandle {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl Eq for CallbackHandle {}
impl std::hash::Hash for CallbackHandle {
    fn hash<H: std::hash::Hasher>(&self, hasher: &mut H) {
        std::hash::Hash::hash(&self.id, hasher);
    }
}

/// A script handler and the component runtime that owns it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HandlerTarget {
    Function {
        instance_key: Option<String>,
        source: String,
        callback: CallbackHandle,
    },
    Root(String),
    Embedded {
        instance_key: String,
        handler: String,
    },
}

impl HandlerTarget {
    pub fn root(handler: impl Into<String>) -> Self {
        Self::Root(handler.into())
    }

    pub fn embedded(instance_key: impl Into<String>, handler: impl Into<String>) -> Self {
        Self::Embedded {
            instance_key: instance_key.into(),
            handler: handler.into(),
        }
    }

    /// Assign an owner to a root handler. Repeated composition is idempotent.
    pub fn namespace(&mut self, instance_key: &str) {
        match self {
            Self::Root(handler) => *self = Self::embedded(instance_key, std::mem::take(handler)),
            Self::Function {
                instance_key: owner,
                ..
            } if owner.is_none() => *owner = Some(instance_key.into()),
            _ => {}
        }
    }

    pub fn handler(&self) -> &str {
        match self {
            Self::Root(handler) | Self::Embedded { handler, .. } => handler,
            Self::Function { source, .. } => source,
        }
    }

    pub fn as_str(&self) -> &str {
        self.handler()
    }

    pub fn instance_key(&self) -> Option<&str> {
        match self {
            Self::Root(_) => None,
            Self::Function { instance_key, .. } => instance_key.as_deref(),
            Self::Embedded { instance_key, .. } => Some(instance_key),
        }
    }

    pub fn dynamic_heap_bytes(&self) -> usize {
        match self {
            Self::Root(handler) => handler.capacity(),
            Self::Function {
                instance_key,
                source,
                ..
            } => instance_key.as_ref().map_or(0, String::capacity) + source.capacity(),
            Self::Embedded {
                instance_key,
                handler,
            } => instance_key.capacity() + handler.capacity(),
        }
    }

    /// Compatibility parser for callers that still submit the former external
    /// string form. Widget trees and composition never store this encoding.
    pub fn from_legacy_serialized(value: impl Into<String>) -> Self {
        const PREFIX: &str = "__mesh_embed__::";
        let value = value.into();
        let Some(rest) = value.strip_prefix(PREFIX) else {
            return Self::Root(value);
        };
        let Some((instance_key, handler)) = rest.rsplit_once("::") else {
            return Self::Root(value);
        };
        Self::embedded(instance_key, handler)
    }
}

impl Deref for HandlerTarget {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        self.handler()
    }
}

impl AsRef<str> for HandlerTarget {
    fn as_ref(&self) -> &str {
        self.handler()
    }
}

impl From<String> for HandlerTarget {
    fn from(handler: String) -> Self {
        Self::Root(handler)
    }
}

impl From<&str> for HandlerTarget {
    fn from(handler: &str) -> Self {
        Self::Root(handler.to_owned())
    }
}

impl PartialEq<str> for HandlerTarget {
    fn eq(&self, other: &str) -> bool {
        self.handler() == other
    }
}

impl PartialEq<&str> for HandlerTarget {
    fn eq(&self, other: &&str) -> bool {
        self.handler() == *other
    }
}

/// Resolved values and binding metadata passed from the frontend compiler to
/// the shell composition host.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComponentCompositionProps {
    /// Public values supplied to the embedded component.
    pub values: AttributeMap,
    /// Function-valued inputs, excluded from JSON configuration and attributes.
    pub callbacks: std::collections::BTreeMap<crate::AttrKey, HandlerTarget>,
    /// Parent-state bindings keyed by public prop name.
    pub bindings: AttributeMap,
    /// Optional parent field receiving the child component instance.
    pub bind_this: Option<String>,
    /// Static texture imports on this embedding, from child export to parent name.
    pub render_imports: std::sync::Arc<[RenderImport]>,
    /// The child slots the parent filled with projected content. The content
    /// itself is built on demand in the parent's scope and never stored here.
    pub slots: std::sync::Arc<[std::sync::Arc<str>]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RenderImport {
    pub exported: std::sync::Arc<str>,
    pub local: std::sync::Arc<str>,
}

impl RenderImport {
    /// Parse up to 16 whitespace-separated `export` or `export=alias` names.
    pub fn parse(value: &str) -> Option<std::sync::Arc<[Self]>> {
        fn valid(name: &str) -> bool {
            !name.is_empty()
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
        }

        let mut names = Vec::new();
        for item in value.split_ascii_whitespace() {
            let (exported, local) = item.split_once('=').unwrap_or((item, item));
            if names.len() == 16 || !valid(exported) || !valid(local) {
                return None;
            }
            names.push(Self {
                exported: exported.into(),
                local: local.into(),
            });
        }
        (!names.is_empty()).then(|| names.into())
    }
}

#[derive(Debug, PartialEq, Eq, Hash)]
pub struct RenderImportScope {
    pub child: std::sync::Arc<str>,
    pub parent: std::sync::Arc<str>,
    pub names: std::sync::Arc<[RenderImport]>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handler_target_namespacing_is_typed_and_idempotent() {
        let mut target = HandlerTarget::root("open");
        target.namespace("@mesh/panel/local:Clock");
        assert_eq!(target.handler(), "open");
        assert_eq!(target.instance_key(), Some("@mesh/panel/local:Clock"));
        target.namespace("other");
        assert_eq!(target.instance_key(), Some("@mesh/panel/local:Clock"));
    }

    #[test]
    fn legacy_handler_strings_are_parsed_only_at_the_compatibility_edge() {
        let target =
            HandlerTarget::from_legacy_serialized("__mesh_embed__::@mesh/panel/local:Clock::open");
        assert_eq!(target.handler(), "open");
        assert_eq!(target.instance_key(), Some("@mesh/panel/local:Clock"));
    }
}
