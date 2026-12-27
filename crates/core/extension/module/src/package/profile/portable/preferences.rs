//! Projection shared by export and import. New preferences are local unless
//! the platform or their owner explicitly opts them into profile exchange.

use super::{Error, InstalledModuleGraph, ShellProfile};
use crate::manifest::{
    SURFACE_EDGE_VALUES, SURFACE_LAYER_VALUES, SurfaceLayoutSection, WINDOW_DECORATIONS_VALUES,
};
use crate::package::{ModuleId, profile::validate_instance_id};
use mesh_core_config::{SHELL_SETTINGS_FIELDS, validate_json_schema, validate_object};
use mesh_core_theme::{ContextVocabulary, ContextWrites, is_standard_token};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value.contains("..")
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

fn surface(source: &SurfaceLayoutSection) -> Option<SurfaceLayoutSection> {
    let choice = |value: &Option<String>, options: &[&str]| {
        value
            .as_ref()
            .filter(|v| options.contains(&v.as_str()))
            .cloned()
    };
    let placement = SurfaceLayoutSection {
        anchor: choice(&source.anchor, SURFACE_EDGE_VALUES),
        layer: choice(&source.layer, SURFACE_LAYER_VALUES),
        visible_on_start: source.visible_on_start,
        blur: source.blur,
        center: source.center,
        output: choice(&source.output, &["primary", "every", "follow"]),
        resizable: source.resizable,
        decorations: choice(&source.decorations, WINDOW_DECORATIONS_VALUES),
        ..Default::default()
    };
    (placement != SurfaceLayoutSection::default()).then_some(placement)
}

fn instance(key: &str) -> bool {
    key.split_once('#')
        .is_some_and(|(module, _)| validate_instance_id(key, module).is_ok())
}

fn context(key: &str, value: &Value) -> bool {
    let vocabulary = ContextVocabulary::shared();
    if vocabulary.key(key).is_none() {
        return false;
    }
    let known = |item: &Value| {
        item.as_str()
            .is_some_and(|v| vocabulary.chain(key, v).is_ok())
    };
    match value {
        Value::Array(values) => !values.is_empty() && values.iter().all(known),
        Value::Object(_) if key == "content" => ContextWrites::from_json(&json!({"content":value}))
            .1
            .is_empty(),
        _ => known(value),
    }
}

pub(super) fn filter_placements(profile: &mut ShellProfile) -> Result<bool, Error> {
    let invalid =
        || Error::Validation("invalid portable profile slot or interface identifier".into());
    let mut omitted = false;
    for root in profile.roots.values_mut() {
        let placement = root.surface.as_ref().and_then(surface);
        omitted |= placement != root.surface;
        root.surface = placement;
    }
    if !profile
        .providers
        .keys()
        .chain(&profile.remove_providers)
        .all(|key| name(key))
    {
        return Err(invalid());
    }
    for (key, slot) in &profile.slots {
        if !name(key)
            || !slot
                .replace
                .keys()
                .chain(slot.replace.values())
                .chain(&slot.suppress)
                .chain(&slot.order)
                .all(|id| ModuleId::parse(id).is_ok())
        {
            return Err(invalid());
        }
    }
    for (id, slots) in &mut profile.node_slots {
        if !instance(id) {
            return Err(invalid());
        }
        for (key, slot) in slots {
            if !name(key) {
                return Err(invalid());
            }
            for node in &mut slot.nodes {
                if !name(&node.id)
                    || !node
                        .contribution
                        .rsplit_once(':')
                        .is_some_and(|(_, key)| name(key))
                {
                    return Err(invalid());
                }
                omitted |= !node.props.is_empty();
                node.props.clear();
            }
        }
    }
    let count = profile.context.len();
    profile.context.retain(|key, value| context(key, value));
    Ok(omitted || count != profile.context.len())
}

fn token(key: &str, value: &Value) -> bool {
    name(key)
        && (is_standard_token(key) || is_standard_token(&format!("--{key}")))
        && (value.is_number()
            || value.is_boolean()
            || value
                .as_str()
                .and_then(|v| v.strip_prefix('#'))
                .is_some_and(|color| {
                    matches!(color.len(), 3 | 4 | 6 | 8)
                        && color.bytes().all(|b| b.is_ascii_hexdigit())
                }))
}

fn theme_pin(graph: &InstalledModuleGraph, pin: &str) -> bool {
    let (module, id) = pin
        .split_once(':')
        .map_or((pin, None), |(module, id)| (module, Some(id)));
    graph
        .module(module)
        .filter(|node| node.trust_allowed)
        .is_some_and(|node| {
            node.manifest
                .mesh
                .contributes
                .themes
                .iter()
                .any(|theme| id.is_none_or(|id| name(id) && theme.id == id))
        })
}

fn fields(value: &Value, allowed: impl Fn(&str, &Value) -> bool) -> Value {
    Value::Object(
        value
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(key, entry)| allowed(key, entry))
            .map(|(key, entry)| (key.clone(), entry.clone()))
            .collect(),
    )
}

fn put(out: &mut Value, key: &str, value: Value) {
    if value.as_object().is_some_and(|items| !items.is_empty()) {
        out[key] = value;
    }
}

fn shell_preferences(graph: &InstalledModuleGraph, raw: &Value) -> Value {
    let valid = validate_object("shell", "", SHELL_SETTINGS_FIELDS, raw, &mut Vec::new());
    let mut shell = json!({});
    put(
        &mut shell,
        "layout",
        fields(&valid["layout"], |key, _| {
            matches!(key, "dock_side" | "banner_position")
        }),
    );
    put(
        &mut shell,
        "fonts",
        fields(&valid["fonts"], |key, _| {
            matches!(key, "base_size" | "shell_scale")
        }),
    );
    let theme = &valid["theme"];
    let mut selected = fields(theme, |key, value| match key {
        "active" => value.as_str().is_some_and(|pin| theme_pin(graph, pin)),
        "mode" => matches!(value.as_str(), Some("light" | "dark")),
        _ => false,
    });
    if let Some(policy @ ("manual" | "follow_system")) =
        theme.pointer("/mode_policy/kind").and_then(Value::as_str)
    {
        selected["mode_policy"] = json!({"kind":policy});
    }
    put(&mut selected, "tokens", fields(&theme["tokens"], token));
    put(&mut selected, "context", fields(&theme["context"], context));
    put(&mut shell, "theme", selected);
    shell
}

fn public(spec: &Value) -> bool {
    spec.get("secret").is_none_or(|secret| secret == false)
}

fn module_preferences(graph: &InstalledModuleGraph, namespace: &str, raw: &Value) -> Value {
    // Another host can use a different provider. Consult the owning
    // declaration without enabling that provider just to read its schema.
    let Some(owner) = graph
        .module(namespace)
        .filter(|node| node.trust_allowed)
        .and_then(|node| node.manifest.mesh.contributes.settings.as_ref())
        .filter(|schema| schema.namespace == namespace && public(&schema.schema))
    else {
        return Value::Null;
    };
    let specs = owner.schema.get("properties").unwrap_or(&owner.schema);
    fields(raw, |key, value| {
        let Some(spec) = specs.get(key) else {
            return false;
        };
        if !name(key) || spec["portable"] != true || !public(spec) {
            return false;
        }
        let allowed = match spec["type"].as_str() {
            Some("number" | "integer") => value.is_number(),
            Some("boolean") => value.is_boolean(),
            Some("string") => spec["enum"].is_array() && value.as_str().is_some_and(name),
            _ => false,
        };
        allowed && validate_json_schema(namespace, key, spec, value, &mut Vec::new()) == *value
    })
}

pub(super) fn portable_settings(
    graph: &InstalledModuleGraph,
    raw: &BTreeMap<String, Value>,
) -> BTreeMap<String, Value> {
    let mut settings = BTreeMap::new();
    for (namespace, value) in raw {
        let selected = if namespace == "shell" {
            shell_preferences(graph, value)
        } else if instance(namespace) {
            let Some(placement) = value
                .get("surface")
                .and_then(|raw| serde_json::from_value(raw.clone()).ok())
                .as_ref()
                .and_then(surface)
            else {
                continue;
            };
            json!({"surface":placement})
        } else {
            module_preferences(graph, namespace, value)
        };
        if selected
            .as_object()
            .is_some_and(|object| !object.is_empty())
        {
            settings.insert(namespace.clone(), selected);
        }
    }
    settings
}
