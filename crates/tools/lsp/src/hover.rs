use tower_lsp::lsp_types::{Hover, HoverContents, MarkupContent, MarkupKind, Position};

use crate::{
    analyzer::script::{element_field_markdown, element_ref_markdown, service_member_markdown},
    document::Document,
    knowledge::{css::CSS_PROPERTIES, mesh_api::{DEMAND_DESCRIPTION, DEMAND_HOOK, MESH_API_ENTRIES, REACTIVE_GLOBALS}, tags::TAG_DEFS},
    module_registry::ModuleRegistry,
    util::{
        Block, StyleContext, TemplateContext, block_at_offset, position_to_offset,
        style_context_at, template_context_at,
    },
};

pub fn hover(doc: &Document, position: Position, registry: &ModuleRegistry) -> Option<Hover> {
    let offset = position_to_offset(&doc.source, position);
    let loc = block_at_offset(doc, offset);
    let content = loc.content;

    let markdown = match &loc.block {
        Block::Template => hover_template(content, loc.offset_in_block)?,
        Block::Style => hover_style(doc, content, loc.offset_in_block)?,
        Block::Script => hover_script(doc, content, loc.offset_in_block, registry)?,
        _ => return None,
    };

    Some(Hover {
        contents: HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value: markdown,
        }),
        range: None,
    })
}

fn hover_template(content: &str, offset: usize) -> Option<String> {
    let (word_start, word_end) = word_span_at(content, offset);
    let word = &content[word_start..word_end];
    if word.is_empty() {
        return None;
    }

    // A word is a tag or an attribute only where the markup puts one: text,
    // attribute values and expressions are full of the same words.
    let tag = match template_context_at(content, word_start) {
        TemplateContext::TagName { .. } => return tag_markdown(word),
        TemplateContext::AttrName { tag } => tag,
        _ if content[..word_start].ends_with("</") => return tag_markdown(word),
        _ => return None,
    };

    if let Some(attr) = TAG_DEFS
        .iter()
        .find(|def| def.name == tag)
        .and_then(|def| def.all_attributes().into_iter().find(|attr| attr.name == word))
    {
        return Some(format!(
            "**`{}`** — {}\n\nUsed by: `<{tag}>`",
            attr.name, attr.description
        ));
    }

    for attr in crate::knowledge::tags::UNIVERSAL_ATTRS {
        if attr.name == word {
            return Some(format!(
                "**`{}`** — {}\n\nDefined on: `MeshElement`",
                attr.name, attr.description
            ));
        }
    }

    for attr in crate::knowledge::tags::EVENT_ATTRS {
        if attr.name == word {
            return Some(format!(
                "**`{}`** — {}\n\nDefined on: `InteractiveElement`",
                attr.name, attr.description
            ));
        }
    }

    for tag in TAG_DEFS {
        for attr in tag.attributes {
            if attr.name == word {
                return Some(format!(
                    "**`{}`** — {}\n\nUsed by: `<{}>`",
                    attr.name, attr.description, tag.name
                ));
            }
        }

        for base in tag.bases {
            for attr in base.attributes {
                if attr.name == word {
                    return Some(format!(
                        "**`{}`** — {}\n\nDefined on: `{}`",
                        attr.name, attr.description, base.name
                    ));
                }
            }
        }
    }

    None
}

fn tag_markdown(name: &str) -> Option<String> {
    let tag = TAG_DEFS.iter().find(|tag| tag.name == name)?;
    let inherits = tag.inherited_base_names();
    let inherits_line = if inherits.is_empty() {
        String::new()
    } else {
        format!("\n\nInherits: `{}`", inherits.join("`, `"))
    };
    Some(format!(
        "**`<{}>`** — {}\n\nCategory: `{}`{}",
        tag.name, tag.description, tag.category, inherits_line,
    ))
}

fn hover_style(doc: &Document, content: &str, offset: usize) -> Option<String> {
    if let Some(prop_name) = prop_call_name_at(content, offset)
        && let Some(markdown) = prop_markdown(doc, prop_name)
    {
        return Some(markdown);
    }

    if let Some(markdown) = hover_context(content, offset) {
        return Some(markdown);
    }

    if matches!(
        style_context_at(content, offset),
        StyleContext::AtRulePrelude { ref rule, .. } if rule == "context"
    ) {
        return None;
    }

    let word = word_at(content, offset);
    if word.is_empty() {
        return None;
    }

    if let Some(prop) = CSS_PROPERTIES.iter().find(|p| p.name == word) {
        return Some(format!(
            "**`{}`**\n\n{}{}",
            prop.name,
            prop.description,
            if prop.values.is_empty() {
                String::new()
            } else {
                format!("\n\nValues: `{}`", prop.values.join("`, `"))
            }
        ));
    }

    None
}

fn hover_context(content: &str, offset: usize) -> Option<String> {
    let offset = offset.min(content.len());
    let (word_start, word_end) = if content.as_bytes().get(offset) == Some(&b'@') {
        word_span_at(content, offset + 1)
    } else {
        word_span_at(content, offset)
    };
    if word_start == word_end {
        return None;
    }
    let word = &content[word_start..word_end];

    if word_start > 0
        && content.as_bytes()[word_start - 1] == b'@'
        && word.eq_ignore_ascii_case("context")
        && matches!(
            style_context_at(content, word_end),
            StyleContext::AtRule { ref prefix } if prefix.eq_ignore_ascii_case("context")
        )
    {
        return Some(context_at_rule_markdown());
    }

    match style_context_at(content, offset) {
        StyleContext::AtRulePrelude { rule, key: None } if rule == "context" => {
            context_key_markdown(word)
        }
        StyleContext::AtRulePrelude {
            rule,
            key: Some(key),
        } if rule == "context" => context_value_markdown(&key, word),
        _ => None,
    }
}

fn context_at_rule_markdown() -> String {
    let keys = mesh_core_theme::ContextVocabulary::shared()
        .keys()
        .collect::<Vec<_>>()
        .join("`, `");
    format!(
        "**`@context`**\n\nRules that apply where the inherited context set satisfies every `(key: value)` term.\n\nKeys: `{keys}`"
    )
}

fn context_key_markdown(key: &str) -> Option<String> {
    let vocabulary = mesh_core_theme::ContextVocabulary::shared();
    let spec = vocabulary.key(key)?;
    let mut lines = vec![
        format!("**`{key}`** context key"),
        format!("Values: `{}`", spec.values.join("` | `")),
    ];
    if let Some(default) = &spec.default {
        lines.push(format!("Default: `{default}`"));
    } else if let Some(derive) = &spec.derive {
        lines.push(format!(
            "Default: derived from `{}` and `{}`",
            derive.from[0], derive.from[1]
        ));
    }
    if spec.ordered {
        lines.push("Ordered: a value also matches every value before it.".to_string());
    }
    if spec.open {
        lines.push(
            "Open: writers may lead with a custom value followed by a fallback.".to_string(),
        );
    }
    Some(lines.join("\n\n"))
}

fn context_value_markdown(key: &str, value: &str) -> Option<String> {
    let vocabulary = mesh_core_theme::ContextVocabulary::shared();
    let spec = vocabulary.key(key)?;
    let chain = vocabulary.chain(key, value).ok()?;
    let chain_display = chain
        .iter()
        .map(|entry| &**entry)
        .collect::<Vec<_>>()
        .join(" → ");
    let mut lines = vec![
        format!("**`{key}: {value}`**"),
        format!("a `{value}` node matches: `{chain_display}`"),
    ];
    if spec.default.as_deref() == Some(value) {
        lines.push(format!("Default value for `{key}`."));
    }
    Some(lines.join("\n\n"))
}

fn hover_script(
    doc: &Document,
    content: &str,
    offset: usize,
    registry: &ModuleRegistry,
) -> Option<String> {
    let before = &content[..offset.min(content.len())];
    let after = &content[offset.min(content.len())..];

    let prefix = before
        .rsplit(|c: char| c.is_whitespace() || c == '(' || c == ',' || c == ';')
        .next()
        .unwrap_or("");
    let suffix_end = after
        .find(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == ';')
        .unwrap_or(after.len());
    let suffix = &after[..suffix_end];

    let token = format!("{}{}", prefix, suffix);

    if let Some(entry) = crate::knowledge::mesh_api::script_library_entries(doc.is_provider())
        .find(|entry| entry.path == token)
    {
        return Some(format!("```luau\n{}\n```\n\n{}", entry.signature, entry.description));
    }

    if doc.is_provider() && token == "on_demand" {
        return Some(format!("```luau\n{DEMAND_HOOK}\n```\n\n{DEMAND_DESCRIPTION}"));
    }

    if !doc.is_provider()
        && let Some((_, signature, description)) =
            REACTIVE_GLOBALS.iter().find(|(name, _, _)| *name == token)
    {
        return Some(format!("```luau\n{signature}\n```\n\n{description}"));
    }

    if let Some(rest) = token.strip_prefix("refs.") {
        let mut parts = rest.split('.');
        let ref_name = parts.next().unwrap_or("");
        if ref_name.is_empty() {
            return Some(
                "`refs` contains template elements declared with `ref=\"...\"` or `id=\"...\"`."
                    .to_string(),
            );
        }

        if let Some(field_name) = parts.next() {
            let element_ref = doc
                .element_refs
                .iter()
                .find(|element_ref| element_ref.name == ref_name)?;
            return element_field_markdown(&element_ref.tag, field_name);
        }

        return element_ref_markdown(doc, ref_name);
    }

    if let Some(rest) = token.strip_prefix("props.") {
        let prop_name = rest.split('.').next().unwrap_or(rest);
        if let Some(markdown) = prop_markdown(doc, prop_name) {
            return Some(markdown);
        }
    }

    if let Some(markdown) = hover_service_member(doc, &token, registry) {
        return Some(markdown);
    }

    if token.starts_with("mesh.") {
        let api_path = token.trim_start_matches("mesh.");
        if let Some(entry) = MESH_API_ENTRIES.iter().find(|e| e.path == api_path && e.available_in(doc.is_provider())) {
            return Some(format!(
                "```lua\n{}\n```\n\n{}{}",
                entry.signature,
                entry.description,
                if entry.backend_only {
                    "\n\n_Backend-only API._"
                } else {
                    ""
                }
            ));
        }
    }

    None
}

fn hover_service_member(doc: &Document, token: &str, registry: &ModuleRegistry) -> Option<String> {
    let separator = token.find(['.', ':'])?;
    let (var_name, member) = token.split_at(separator);
    let member = member.strip_prefix(['.', ':'])?;
    let interface = doc.interface_proxies.get(var_name)?;
    service_member_markdown(var_name, interface, member, registry)
}

#[cfg(test)]
mod tests {
    use mesh_core_service::parse_interface_contract;
    use tower_lsp::lsp_types::{HoverContents, Url};

    use super::{hover, hover_template};
    use crate::{document::Document, module_registry::ModuleRegistry, util::offset_to_position};

    #[test]
    fn gesture_and_touch_hover_uses_event_documentation() {
        for handler in ["onswipe", "onpinch", "ontouchstart", "ontap", "onlongpress"] {
            let source = format!("<box {handler}={{handle}} />");
            let markdown = hover_template(&source, source.find(handler).unwrap() + handler.len() / 2)
                .unwrap_or_else(|| panic!("missing hover for {handler}"));
            assert!(markdown.contains(handler));
            assert!(markdown.contains("InteractiveElement"));
        }
    }

    #[test]
    fn template_hover_names_tags_and_attributes_only_where_markup_has_them() {
        let source = "<button label=\"text\" class=\"row icon\" title={label}>text label</button>";
        let at = |needle: &str, nth: usize| {
            let offset = source.match_indices(needle).nth(nth).unwrap().0 + 1;
            hover_template(source, offset)
        };

        assert!(at("button", 0).unwrap().starts_with("**`<button>`**"));
        assert!(at("button", 1).unwrap().starts_with("**`<button>`**"));
        let attribute = at("label", 0).unwrap();
        assert!(attribute.starts_with("**`label`**"), "{attribute}");
        assert!(at("class", 0).is_some());
        for (word, nth) in [("text", 0), ("row", 0), ("icon", 0), ("label", 1), ("text", 1), ("label", 2)] {
            assert_eq!(at(word, nth), None, "{word} #{nth}");
        }
    }

    #[test]
    fn provider_hovers_explain_initial_demand_and_changes() {
        let source = "function on_demand(self, active)\nend\nlocal active = mesh.service.has_consumers()";
        let doc = Document::new(Url::parse("file:///main.luau").unwrap(), source.into());
        let registry = ModuleRegistry::empty();
        let hook = hover_at(&doc, source.find("on_demand").unwrap(), &registry);
        let query = hover_at(&doc, source.find("has_consumers").unwrap(), &registry);
        assert!(hook.contains("mesh.service.has_consumers()"));
        assert!(query.contains("on_demand(self, active)"));
    }

    #[test]
    fn computed_hover_explains_reads_and_global_values() {
        let source = "<template></template>\n\n<script lang=\"luau\">\nlabel = computed(function() return 1 end)\n</script>\n";
        let doc = Document::new(Url::parse("file:///test.mesh").unwrap(), source.into());
        let markdown = hover_at(&doc, source.find("computed").unwrap() + 2, &ModuleRegistry::empty());
        assert!(markdown.contains("computed(fn: () -> T): Computed<T>"), "{markdown}");
        assert!(markdown.contains("reads as its value"), "{markdown}");
    }

    #[test]
    fn service_member_hover_uses_declared_contract_documentation() {
        let source = r#"<template></template>

<script lang="luau">
local audio = require("mesh.audio")
audio.percent
audio.set_volume()
</script>
"#;
        let doc = Document::new(Url::parse("file:///test.mesh").unwrap(), source.into());
        let mut registry = ModuleRegistry::empty();
        let contract = parse_interface_contract(
            "mesh.audio",
            "1.0",
            &serde_json::json!({
                "state": {
                    "percent": { "type": "float", "description": "Current volume." }
                },
                "methods": { "set_volume": "(percent: float) -> Result" },
                "events": {},
                "types": {}
            }),
        )
        .unwrap();
        registry
            .interface_contracts
            .insert("mesh.audio".into(), contract);

        let field = hover_at(&doc, source.find("percent").unwrap(), &registry);
        assert!(field.contains("audio.percent"));
        assert!(field.contains("number"));
        assert!(field.contains("Current volume."));

        let command = hover_at(&doc, source.find("set_volume").unwrap(), &registry);
        assert!(command.contains("audio.set_volume"));
        assert!(
            command
                .contains("set_volume(percent: number): Ticket<{ ok: boolean, error: string? }>")
        );
        assert!(command.contains("Typed command declared by `mesh.audio`."));
    }

    #[test]
    fn context_prelude_hover_explains_at_rule_keys_and_values() {
        let source = r#"<template><box class="frame" /></template>

<style>
@context (form: glyph) and (density: compact) {
  .frame { gap: 4px; }
}
@context (content: detail) {
  .frame { padding: 8px; }
}
</style>
"#;
        let doc = Document::new(Url::parse("file:///test.mesh").unwrap(), source.into());
        let registry = ModuleRegistry::empty();

        let at_pos = source.find("@context").unwrap();
        for offset in [at_pos, at_pos + 1, at_pos + 4] {
            let markdown = hover_at(&doc, offset, &registry);
            assert!(markdown.contains("`@context`"), "{markdown}");
            assert!(markdown.contains("orientation"), "{markdown}");
        }

        let form_pos = source.find("form").unwrap();
        let form_hover = hover_at(&doc, form_pos + 2, &registry);
        assert!(form_hover.contains("`form`"), "{form_hover}");
        assert!(form_hover.contains("glyph"), "{form_hover}");
        assert!(form_hover.contains("Default: `regular`"), "{form_hover}");

        let glyph_pos = source.find("glyph").unwrap();
        let glyph_hover = hover_at(&doc, glyph_pos + 2, &registry);
        assert!(glyph_hover.contains("glyph → compact → regular"), "{glyph_hover}");

        let density_pos = source.find("density").unwrap();
        let density_hover = hover_at(&doc, density_pos + 3, &registry);
        assert!(density_hover.contains("`density`"), "{density_hover}");
        assert!(density_hover.contains("spacious"), "{density_hover}");

        let compact_pos = source.find("compact").unwrap();
        let compact_hover = hover_at(&doc, compact_pos + 3, &registry);
        assert!(compact_hover.contains("`density: compact`"), "{compact_hover}");
        assert!(compact_hover.contains("matches: `compact`"), "{compact_hover}");

        let content_pos = source.find("content").unwrap();
        let content_hover = hover_at(&doc, content_pos + 3, &registry);
        assert!(content_hover.contains("derived from `form` and `density`"), "{content_hover}");
        assert!(content_hover.contains("Ordered"), "{content_hover}");

        let detail_pos = source.find("detail").unwrap();
        let detail_hover = hover_at(&doc, detail_pos + 2, &registry);
        assert!(detail_hover.contains("detail → useful → essential"), "{detail_hover}");

        let gap_pos = source.find("gap").unwrap();
        let gap_hover = hover_at(&doc, gap_pos + 1, &registry);
        assert!(gap_hover.contains("`gap`"), "{gap_hover}");
    }

    #[test]
    fn context_prelude_hover_ignores_unknown_terms_and_does_not_leak_outside() {
        let source = r#"<template><box class="form" /></template>

<style>
@context (color: red) and (form: bogus) {
  .form { color: red; }
}
</style>
"#;
        let doc = Document::new(Url::parse("file:///test.mesh").unwrap(), source.into());
        let registry = ModuleRegistry::empty();

        // Unknown context key `color` inside `@context (...)` does not fall through to CSS `color`.
        let unknown_key = source.find("color").unwrap();
        assert!(hover(&doc, offset_to_position(&doc.source, unknown_key + 2), &registry).is_none());

        // Unknown context value `bogus` returns no hover.
        let unknown_value = source.find("bogus").unwrap();
        assert!(hover(&doc, offset_to_position(&doc.source, unknown_value + 2), &registry).is_none());

        // Class selector `.form` does not trigger context key hover.
        let selector_form = source.rfind("form").unwrap();
        assert!(hover(&doc, offset_to_position(&doc.source, selector_form + 2), &registry).is_none());

        // Real CSS property `color` inside the rule body still hovers normally.
        let css_color = source.rfind("color").unwrap();
        let markdown = hover_at(&doc, css_color + 2, &registry);
        assert!(markdown.contains("`color`"), "{markdown}");
    }

    #[test]
    fn prop_hover_ends_with_its_call() {
        let source = "<props>\n{\n    track_width = { type = \"size\", default = \"4px\" },\n}\n</props>\n\n<template><box class=\"a\" /></template>\n\n<style>\n.a { width: prop(track_width); color: red; }\n</style>\n";
        let doc = Document::new(Url::parse("file:///test.mesh").unwrap(), source.into());
        let registry = ModuleRegistry::empty();

        let argument = source.rfind("track_width").unwrap();
        assert!(hover_at(&doc, argument + 2, &registry).contains("**`track_width`** prop"));

        let after = hover_at(&doc, source.rfind("color").unwrap() + 2, &registry);
        assert!(after.contains("`color`") && !after.contains("track_width"), "{after}");
    }

    fn hover_at(doc: &Document, offset: usize, registry: &ModuleRegistry) -> String {
        let hover = hover(doc, offset_to_position(&doc.source, offset), registry).expect("hover");
        let HoverContents::Markup(markdown) = hover.contents else {
            panic!("expected markdown hover");
        };
        markdown.value
    }
}

fn prop_markdown(doc: &Document, prop_name: &str) -> Option<String> {
    let prop = doc
        .parsed
        .as_ref()
        .and_then(|parsed| parsed.props.as_ref())?
        .props
        .iter()
        .find(|prop| prop.name == prop_name)?;
    Some(format!(
        "**`{}`** prop\n\nType: `{}` / Lua `{}`{}{}",
        prop.name,
        prop.ty.as_str(),
        prop.ty.lua_type(),
        prop.default
            .as_ref()
            .map(|value| format!("\n\nDefault: `{}`", prop_default_label(value)))
            .unwrap_or_default(),
        prop.label
            .as_ref()
            .map(|label| format!("\n\nLabel: {}", prop_label(label)))
            .unwrap_or_default()
    ))
}

fn prop_default_label(value: &mesh_core_component::PropValue) -> String {
    match value {
        mesh_core_component::PropValue::String(value) => value.clone(),
        mesh_core_component::PropValue::Number(value) => value.to_string(),
        mesh_core_component::PropValue::Bool(value) => value.to_string(),
    }
}

fn prop_label(label: &mesh_core_component::LocalizedLabel) -> String {
    match label {
        mesh_core_component::LocalizedLabel::Literal(value) => format!("`{value}`"),
        mesh_core_component::LocalizedLabel::Translation { key, fallback } => {
            if let Some(fallback) = fallback {
                format!("`{key}` (`{fallback}`)")
            } else {
                format!("`{key}`")
            }
        }
    }
}

/// The prop named by the `prop(...)` call that contains `offset`.
fn prop_call_name_at(source: &str, offset: usize) -> Option<&str> {
    let offset = offset.min(source.len());
    let call_start = source[..offset].rfind("prop(")?;
    let after_start = call_start + "prop(".len();
    let after = &source[after_start..];
    let close = after.find(')')?;
    if offset > after_start + close {
        return None;
    }
    let name = after[..close].trim();
    if name.is_empty() { None } else { Some(name) }
}

/// Extract the word (alphanumeric + hyphens) around a byte offset.
fn word_at(source: &str, offset: usize) -> &str {
    let (start, end) = word_span_at(source, offset);
    &source[start..end]
}

fn word_span_at(source: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(source.len());
    let bytes = source.as_bytes();

    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';

    let start = bytes[..offset]
        .iter()
        .rposition(|&b| !is_word(b))
        .map(|p| p + 1)
        .unwrap_or(0);

    let end = bytes[offset..]
        .iter()
        .position(|&b| !is_word(b))
        .map(|p| p + offset)
        .unwrap_or(source.len());

    (start, end)
}
