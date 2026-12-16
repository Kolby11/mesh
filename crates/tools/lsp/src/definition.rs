use std::path::{Path, PathBuf};

use mesh_core_component::{
    ComponentFile, ComponentImportTarget,
    parser::{parse_component, parse_component_for_tooling},
};
use tower_lsp::lsp_types::{GotoDefinitionResponse, Location, Position, Range, Url};

use crate::{
    document::{ByteSpan, Document, ScriptSymbolKind},
    module_registry::ModuleRegistry,
    util::{Block, block_at_offset, position_to_offset},
};

pub fn definition(
    doc: &Document,
    position: Position,
    registry: &ModuleRegistry,
) -> Option<GotoDefinitionResponse> {
    let offset = position_to_offset(&doc.source, position);
    let loc = block_at_offset(doc, offset);

    let location = match loc.block {
        Block::Template => template_definition(doc, offset, registry),
        Block::Script => script_definition(doc, offset, registry),
        _ => None,
    }?;

    Some(GotoDefinitionResponse::Scalar(location))
}

fn template_definition(
    doc: &Document,
    offset: usize,
    registry: &ModuleRegistry,
) -> Option<Location> {
    let token = identifier_at(&doc.source, offset, true)?;

    if cursor_is_component_tag(doc, token.start) {
        if let Some(location) = resolve_component_target(doc, &token.text, registry) {
            return Some(location);
        }
    }

    resolve_script_symbol(doc, &token.text)
}

fn script_definition(doc: &Document, offset: usize, registry: &ModuleRegistry) -> Option<Location> {
    let token = identifier_at(&doc.source, offset, false)?;

    if let Some(location) = resolve_component_target(doc, &token.text, registry) {
        return Some(location);
    }

    resolve_script_symbol(doc, &token.text)
}

fn resolve_script_symbol(doc: &Document, name: &str) -> Option<Location> {
    let symbol = doc
        .script_symbols
        .iter()
        .find(|symbol| symbol.name == name && symbol.kind == ScriptSymbolKind::Function)
        .or_else(|| doc.script_symbols.iter().find(|symbol| symbol.name == name))?;

    Some(Location::new(
        doc.uri.clone(),
        range_from_span(&doc.source, symbol.span),
    ))
}

fn resolve_component_target(
    doc: &Document,
    name: &str,
    registry: &ModuleRegistry,
) -> Option<Location> {
    let import = doc.imports.iter().find(|import| import.alias == name);
    let path = if let Some(import) = import {
        resolve_import_target(doc, &import.target, registry)?
    } else {
        let module_id = registry.exported_component_tags().get(name)?;
        resolve_module_entrypoint(registry, module_id)?
    };

    let uri = Url::from_file_path(&path).ok()?;
    Some(Location::new(
        uri,
        Range::new(Position::new(0, 0), Position::new(0, 0)),
    ))
}

pub(crate) fn resolve_import_target(
    doc: &Document,
    target: &ComponentImportTarget,
    registry: &ModuleRegistry,
) -> Option<PathBuf> {
    match target {
        ComponentImportTarget::ComponentLocal(path) => resolve_local_component_path(doc, path),
        ComponentImportTarget::ComponentModule(module_id) => {
            resolve_module_entrypoint(registry, module_id)
        }
        ComponentImportTarget::ModulePath { module, path } => {
            resolve_component_export(registry, module, path)
        }
        ComponentImportTarget::InterfaceApi { .. } => None,
    }
}

fn resolve_component_export(
    registry: &ModuleRegistry,
    module_id: &str,
    export: &str,
) -> Option<PathBuf> {
    let entry = registry
        .manifests
        .get(module_id)?
        .exports
        .components
        .get(export)?;
    mesh_core_module::package::resolve_contained_module_file(
        registry.module_dirs.get(module_id)?,
        entry,
        "module component import",
    )
    .ok()
}

pub(crate) fn load_imported_component(
    doc: &Document,
    tag: &str,
    registry: &ModuleRegistry,
) -> Option<ComponentFile> {
    let import = doc.imports.iter().find(|import| import.alias == tag)?;
    let path = resolve_import_target(doc, &import.target, registry)?;
    let source = std::fs::read_to_string(path).ok()?;
    parse_component(&source)
        .or_else(|_| parse_component_for_tooling(&source))
        .ok()
}

fn resolve_module_entrypoint(registry: &ModuleRegistry, module_id: &str) -> Option<PathBuf> {
    let module_root = registry.module_dirs.get(module_id)?;
    let entrypoint = registry.module_entrypoint(module_id)?;
    let relative = entrypoint.strip_prefix(module_root).ok()?.to_str()?;
    mesh_core_module::package::resolve_contained_module_file(
        module_root,
        relative,
        "module component import",
    )
    .ok()
}

fn resolve_local_component_path(doc: &Document, path: &str) -> Option<PathBuf> {
    let doc_path = doc.uri.to_file_path().ok()?;
    let module_root = find_module_root(&doc_path)?;
    mesh_core_module::package::resolve_contained_component_file(
        &module_root,
        &doc_path,
        path,
        "local component import",
    )
    .ok()
}

fn find_module_root(path: &Path) -> Option<PathBuf> {
    let mut current = path.parent()?;
    loop {
        let directory = std::fs::symlink_metadata(current).ok()?;
        if directory.file_type().is_symlink() || !directory.is_dir() {
            return None;
        }
        let manifest = current.join("module.json");
        if std::fs::symlink_metadata(&manifest)
            .ok()
            .is_some_and(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
        {
            return std::fs::canonicalize(current).ok();
        }
        current = current.parent()?;
    }
}

fn cursor_is_component_tag(doc: &Document, token_start: usize) -> bool {
    let Some(span) = doc.block_content_span("template") else {
        return false;
    };
    if !(span.start..=span.end).contains(&token_start) {
        return false;
    }

    let before = &doc.source[span.start..token_start];
    let last_lt = before.rfind('<');
    let last_gt = before.rfind('>');
    matches!(last_lt, Some(lt) if last_gt.is_none_or(|gt| gt < lt))
}

struct Identifier<'a> {
    start: usize,
    text: &'a str,
}

fn identifier_at(source: &str, offset: usize, allow_hyphen: bool) -> Option<Identifier<'_>> {
    let bytes = source.as_bytes();
    if bytes.is_empty() {
        return None;
    }

    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || (allow_hyphen && b == b'-');

    let mut probe = offset.min(bytes.len().saturating_sub(1));
    if !is_ident(bytes[probe]) {
        if probe > 0 && is_ident(bytes[probe - 1]) {
            probe -= 1;
        } else {
            return None;
        }
    }

    let mut start = probe;
    while start > 0 && is_ident(bytes[start - 1]) {
        start -= 1;
    }

    let mut end = probe + 1;
    while end < bytes.len() && is_ident(bytes[end]) {
        end += 1;
    }

    Some(Identifier {
        start,
        text: &source[start..end],
    })
}

fn range_from_span(source: &str, span: ByteSpan) -> Range {
    Range::new(
        crate::util::offset_to_position(source, span.start),
        crate::util::offset_to_position(source, span.end),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Document;

    fn fixture_position(source: &str) -> (String, Position) {
        let marker = "$0";
        let idx = source.find(marker).expect("cursor marker");
        let source = source.replacen(marker, "", 1);
        let pos = crate::util::offset_to_position(&source, idx);
        (source, pos)
    }

    #[test]
    fn template_custom_component_definitions_resolve_to_local_file() {
        let root = std::env::temp_dir().join(format!(
            "mesh-lsp-definition-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let source_path = root.join("src/main.mesh");
        let target_path = root.join("src/components/theme-button.mesh");
        std::fs::create_dir_all(target_path.parent().unwrap()).unwrap();
        std::fs::write(root.join("module.json"), "{}").unwrap();
        std::fs::write(&target_path, "<template><button /></template>").unwrap();
        std::fs::write(&source_path, "").unwrap();
        let (source, position) = fixture_position(
            r#"<template>
  <ThemeBut$0ton />
</template>

<script lang="luau">
local ThemeButton = require("./components/theme-button.mesh")
</script>
"#,
        );
        let doc = Document::new(Url::from_file_path(&source_path).unwrap(), source);
        let location = definition(&doc, position, &ModuleRegistry::empty())
            .and_then(|response| match response {
                GotoDefinitionResponse::Scalar(location) => Some(location),
                _ => None,
            })
            .expect("component definition");

        assert_eq!(
            location.uri.to_file_path().unwrap(),
            target_path.canonicalize().unwrap()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn local_component_definitions_reject_paths_outside_the_module() {
        let root =
            std::env::temp_dir().join(format!("mesh-lsp-definition-safety-{}", std::process::id()));
        let source_path = root.join("src/main.mesh");
        std::fs::create_dir_all(source_path.parent().unwrap()).unwrap();
        std::fs::write(root.join("module.json"), "{}").unwrap();
        std::fs::write(&source_path, "").unwrap();
        let outside = root.parent().unwrap().join(format!(
            "mesh-lsp-definition-outside-{}",
            std::process::id()
        ));
        std::fs::write(&outside, "<template />").unwrap();

        let doc = Document::new(
            Url::from_file_path(&source_path).unwrap(),
            "<template></template>\n<script lang=\"luau\"></script>".into(),
        );
        assert!(
            resolve_import_target(
                &doc,
                &ComponentImportTarget::ComponentLocal("../../outside".into()),
                &ModuleRegistry::empty(),
            )
            .is_none()
        );
        assert!(
            resolve_import_target(
                &doc,
                &ComponentImportTarget::ComponentLocal(outside.to_string_lossy().into_owned()),
                &ModuleRegistry::empty(),
            )
            .is_none()
        );
        assert!(
            resolve_import_target(
                &doc,
                &ComponentImportTarget::ComponentLocal("./missing.mesh".into()),
                &ModuleRegistry::empty(),
            )
            .is_none()
        );

        std::fs::remove_file(outside).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn module_component_definitions_require_existing_contained_entrypoints() {
        let root = std::env::temp_dir().join(format!(
            "mesh-lsp-module-definition-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let module_root = root.join("module");
        let entrypoint = module_root.join("src/main.mesh");
        let outside = root.join("outside.mesh");
        std::fs::create_dir_all(entrypoint.parent().unwrap()).unwrap();
        std::fs::write(&entrypoint, "<template><button /></template>").unwrap();
        std::fs::write(&outside, "<template><button /></template>").unwrap();

        let doc = Document::new(
            Url::parse("file:///workspace/main.mesh").unwrap(),
            "<template></template>".into(),
        );
        let mut registry = ModuleRegistry::empty();
        registry
            .module_dirs
            .insert("@mesh/component".into(), module_root.clone());
        registry
            .module_entrypoints
            .insert("@mesh/component".into(), entrypoint.clone());

        assert_eq!(
            resolve_import_target(
                &doc,
                &ComponentImportTarget::ComponentModule("@mesh/component".into()),
                &registry,
            ),
            Some(entrypoint.canonicalize().unwrap())
        );

        registry
            .module_entrypoints
            .insert("@mesh/missing".into(), module_root.join("src/missing.mesh"));
        registry
            .module_dirs
            .insert("@mesh/missing".into(), module_root.clone());
        assert!(
            resolve_import_target(
                &doc,
                &ComponentImportTarget::ComponentModule("@mesh/missing".into()),
                &registry,
            )
            .is_none()
        );

        registry
            .module_entrypoints
            .insert("@mesh/outside".into(), outside);
        registry
            .module_dirs
            .insert("@mesh/outside".into(), module_root);
        assert!(
            resolve_import_target(
                &doc,
                &ComponentImportTarget::ComponentModule("@mesh/outside".into()),
                &registry,
            )
            .is_none()
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn script_function_definitions_resolve_in_same_file() {
        let (source, position) = fixture_position(
            r#"<template></template>

<script lang="luau">
local function apply_theme()
end

appl$0y_theme()
</script>
"#,
        );
        let doc = Document::new(
            Url::parse("file:///workspace/module/src/main.mesh").unwrap(),
            source,
        );
        let location = definition(&doc, position, &ModuleRegistry::empty())
            .and_then(|response| match response {
                GotoDefinitionResponse::Scalar(location) => Some(location),
                _ => None,
            })
            .expect("function definition");

        assert_eq!(location.uri, doc.uri);
        assert_eq!(location.range.start.line, 3);
    }

    #[test]
    fn template_handler_references_resolve_to_script_function() {
        let (source, position) = fixture_position(
            r#"<template>
  <button onclick={onTogg$0leThemeSurface} />
</template>

<script lang="luau">
function onToggleThemeSurface(event)
end
</script>
"#,
        );
        let doc = Document::new(
            Url::parse("file:///workspace/module/src/main.mesh").unwrap(),
            source,
        );
        let location = definition(&doc, position, &ModuleRegistry::empty())
            .and_then(|response| match response {
                GotoDefinitionResponse::Scalar(location) => Some(location),
                _ => None,
            })
            .expect("handler definition");

        assert_eq!(location.uri, doc.uri);
        assert_eq!(location.range.start.line, 5);
    }
}
