//! Language support for module manifests, root graph configs and bundle
//! descriptors. [`schema`] supplies editor metadata to [`crate::json`].

use tower_lsp::lsp_types::{
    CompletionItem, Diagnostic, DiagnosticSeverity, Hover, NumberOrString, Position, Range, Url,
};

use crate::json;

pub mod schema;

pub use schema::ManifestFlavor;

/// True if `uri` points at a manifest file the LSP should serve as JSON.
pub fn is_manifest_uri(uri: &Url) -> bool {
    matches!(
        uri.path().rsplit('/').next(),
        Some("module.json" | "bundle.json")
    )
}

/// A parsed-on-demand manifest document.
pub struct ManifestDocument {
    pub uri: Url,
    pub source: String,
    pub flavor: ManifestFlavor,
}

impl ManifestDocument {
    pub fn new(uri: Url, source: String) -> Self {
        let flavor = if uri.path().rsplit('/').next() == Some("bundle.json") {
            ManifestFlavor::Bundle
        } else {
            detect_flavor(&source)
        };
        Self {
            uri,
            source,
            flavor,
        }
    }
}

pub fn complete(doc: &ManifestDocument, position: Position) -> Vec<CompletionItem> {
    json::complete::complete(&schema::root(doc.flavor), &doc.source, position)
}

pub fn hover(doc: &ManifestDocument, position: Position) -> Option<Hover> {
    json::hover::hover(&schema::root(doc.flavor), &doc.source, position)
}

/// Editor-schema diagnostics plus runtime validation of the open document.
pub fn diagnostics(doc: &ManifestDocument) -> Vec<Diagnostic> {
    let source = &doc.source;
    let mut out = json::diagnostics::check(&schema::root(doc.flavor), source, "mesh-manifest");

    // A syntax error is reported alone; do not pile runtime parse failures on it.
    let has_syntax_error = out
        .iter()
        .any(|d| d.message.starts_with("JSON syntax error"));

    if !has_syntax_error && let Err(error) = canonical_validation(doc.flavor, source) {
        out.push(canonical_diagnostic(source, doc.flavor, error));
    }
    if !has_syntax_error && doc.flavor == ManifestFlavor::Module {
        out.extend(contract_diagnostics(source));
    }

    out
}

/// Compile every inline contract (`mesh.interface` and `mesh.interfaces[]`)
/// the way the module graph will, so a bad type or signature is marked while
/// it is typed rather than when the graph loads.
fn contract_diagnostics(source: &str) -> Vec<Diagnostic> {
    let Ok(manifest) = serde_json::from_str::<serde_json::Value>(source) else {
        return Vec::new();
    };
    let mesh = &manifest["mesh"];
    let declarations = std::iter::once(&mesh["interface"])
        .chain(mesh["interfaces"].as_array().into_iter().flatten());
    let mut out = Vec::new();
    for declaration in declarations {
        let contract = &declaration["contract"];
        if !contract.is_object() {
            continue;
        }
        let name = declaration["name"].as_str().unwrap_or("contract");
        let version = declaration["version"].as_str().unwrap_or("1.0");
        if let Err(error) = mesh_core_service::parse_compiled_contract(name, version, contract) {
            let message = error.to_string();
            out.push(Diagnostic {
                range: contract_error_range(source, &message),
                severity: Some(DiagnosticSeverity::ERROR),
                source: Some("mesh-runtime".into()),
                code: Some(NumberOrString::String("mesh.manifest.contract".into())),
                message,
                ..Default::default()
            });
        }
    }
    out
}

/// The source text a contract error names: the longest quoted token or
/// `section.member` path from the message found after the first `contract`
/// key, else that key.
fn contract_error_range(source: &str, message: &str) -> Range {
    let contract_key = json::diagnostics::find_key_range(source, "contract");
    let start = source.find("\"contract\"").unwrap_or(0);
    let mut candidates = Vec::new();
    for quote in ['\'', '"'] {
        candidates.extend(message.split(quote).skip(1).step_by(2).map(str::to_string));
    }
    for section in ["state.", "methods.", "events.", "types."] {
        for (index, _) in message.match_indices(section) {
            let rest = &message[index + section.len()..];
            let member: String = rest
                .chars()
                .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                .collect();
            candidates.push(format!("\"{member}\""));
        }
    }
    candidates.retain(|token| token.trim_matches('"').len() >= 2);
    candidates.sort_by_key(|token| std::cmp::Reverse(token.len()));
    for token in candidates {
        if let Some(offset) = source[start..].find(&token) {
            let offset = start + offset;
            return json::diagnostics::range_at(source, offset, offset + token.len());
        }
    }
    contract_key.unwrap_or_else(|| json::diagnostics::range_at(source, 0, 1))
}

fn canonical_validation(
    flavor: ManifestFlavor,
    source: &str,
) -> Result<(), mesh_core_module::package::ModuleManifestError> {
    match flavor {
        ManifestFlavor::Bundle => {
            mesh_core_module::package::StagedBundle::validate_descriptor(source)
        }
        ManifestFlavor::Module => {
            mesh_core_module::package::ModuleManifest::from_json_str(source).map(|_| ())
        }
        ManifestFlavor::RootConfig => {
            mesh_core_module::package::RootModuleGraphManifest::from_json_str(source).map(|_| ())
        }
    }
}

fn canonical_diagnostic(
    source: &str,
    flavor: ManifestFlavor,
    error: mesh_core_module::package::ModuleManifestError,
) -> Diagnostic {
    let (severity, range, message) = match error {
        mesh_core_module::package::ModuleManifestError::Json {
            source: parse_error,
            ..
        } => {
            let offset = json::line_col_to_offset(source, parse_error.line(), parse_error.column());
            (
                DiagnosticSeverity::ERROR,
                json::diagnostics::range_at(source, offset, offset.saturating_add(1)),
                format!("runtime manifest JSON error: {parse_error}"),
            )
        }
        mesh_core_module::package::ModuleManifestError::Diagnostic { diagnostic } => {
            let range = diagnostic
                .field_path
                .as_deref()
                .and_then(|path| field_range(source, path))
                .or_else(|| json::diagnostics::find_key_range(source, "mesh"))
                .unwrap_or_else(|| json::diagnostics::range_at(source, 0, 1));
            let message = if diagnostic.suggested_action.trim().is_empty() {
                diagnostic.message
            } else {
                format!(
                    "{}; suggested action: {}",
                    diagnostic.message, diagnostic.suggested_action
                )
            };
            let severity = match diagnostic.severity {
                mesh_core_module::package::ModuleManifestDiagnosticSeverity::Warning => {
                    DiagnosticSeverity::WARNING
                }
                mesh_core_module::package::ModuleManifestDiagnosticSeverity::Error => {
                    DiagnosticSeverity::ERROR
                }
            };
            (severity, range, format!("runtime manifest: {message}"))
        }
        mesh_core_module::package::ModuleManifestError::Validation(message) => {
            let range = validation_range(source, &message);
            (
                DiagnosticSeverity::ERROR,
                range,
                format!("runtime manifest validation: {message}"),
            )
        }
        error => (
            DiagnosticSeverity::ERROR,
            validation_range(source, ""),
            format!("runtime manifest validation: {error}"),
        ),
    };

    let flavor_code = match flavor {
        ManifestFlavor::Bundle => "bundle",
        ManifestFlavor::Module => "module",
        ManifestFlavor::RootConfig => "root",
    };
    Diagnostic {
        range,
        severity: Some(severity),
        source: Some("mesh-runtime".into()),
        code: Some(NumberOrString::String(format!(
            "mesh.manifest.runtime.{flavor_code}"
        ))),
        message,
        ..Default::default()
    }
}

fn field_range(source: &str, field_path: &str) -> Option<Range> {
    let key = field_path
        .rsplit(|character| character == '.' || character == '[')
        .next()?
        .trim_end_matches(']');
    (!key.is_empty()).then(|| json::diagnostics::find_key_range(source, key))?
}

fn validation_range(source: &str, message: &str) -> Range {
    if let Some(path) = message
        .find("mesh.")
        .map(|start| &message[start..])
        .and_then(|path| {
            let end = path.find(|character: char| {
                character.is_whitespace() || matches!(character, '\'' | '"' | '`' | ':' | ',' | ')')
            });
            Some(&path[..end.unwrap_or(path.len())])
        })
        && let Some(range) = field_range(source, path)
    {
        return range;
    }

    for key in [
        "schemaVersion",
        "modulesDir",
        "capabilityApprovals",
        "trustPolicy",
        "version",
        "name",
        "mesh",
    ] {
        if message.contains(key)
            && let Some(range) = json::diagnostics::find_key_range(source, key)
        {
            return range;
        }
    }

    json::diagnostics::find_key_range(source, "mesh")
        .unwrap_or_else(|| json::diagnostics::range_at(source, 0, 1))
}

/// The markdown body of a hover, for tests.
#[cfg(test)]
fn hover_text(hover: &Hover) -> String {
    use tower_lsp::lsp_types::{HoverContents, MarkupContent, MarkupKind};
    match &hover.contents {
        HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value,
        }) => value.clone(),
        _ => String::new(),
    }
}

/// Decide whether a manifest is a per-module manifest or the root graph config.
///
/// The root config is identified by `mesh.schemaVersion` / `mesh.modulesDir`;
/// a per-module manifest by `mesh.kind` / `mesh.apiVersion`. Anything else
/// defaults to the per-module flavor (the common case).
fn detect_flavor(source: &str) -> ManifestFlavor {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(source) else {
        // An incomplete document has no trustworthy object structure. Keep
        // the common per-module default rather than treating quoted text or a
        // key in an unrelated, malformed region as a root graph config.
        return ManifestFlavor::Module;
    };

    let mesh = value.get("mesh");
    let has = |key: &str| mesh.and_then(|m| m.get(key)).is_some();

    if has("schemaVersion")
        || has("modulesDir")
        || has("installDir")
        || has("providers")
        || has("host")
        || has("readOnlyRoots")
    {
        ManifestFlavor::RootConfig
    } else {
        ManifestFlavor::Module
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(src: &str) -> ManifestDocument {
        ManifestDocument::new(
            Url::parse("file:///m/module.json").unwrap(),
            src.to_string(),
        )
    }

    fn complete_at(src: &str) -> Vec<String> {
        let offset = src.find('|').expect("need a | cursor marker");
        let clean = src.replacen('|', "", 1);
        complete(
            &doc(&clean),
            crate::util::offset_to_position(&clean, offset),
        )
        .into_iter()
        .map(|i| i.label)
        .collect()
    }

    const CONTRACT_PREFIX: &str = r#"{ "name": "@a/i", "version": "1.0.0", "mesh": {
        "apiVersion": "0.1", "kind": "interface",
        "interface": { "name": "a.i", "version": "1.0", "contract": {
            "types": { "Action": { "key": "string" }, "Notification": { "id": "int" } },"#;

    fn contract_completion(body: &str) -> Vec<String> {
        complete_at(&format!("{CONTRACT_PREFIX}{body} }} }} }} }}"))
    }

    #[test]
    fn contract_type_strings_suggest_declared_types_and_primitives() {
        let labels = contract_completion(r#""state": { "items": "No|" }"#);
        assert_eq!(labels, ["Notification"]);
        let labels = contract_completion(r#""state": { "items": "|" }"#);
        for expected in ["Action", "Notification", "string", "int", "blob", "Result"] {
            assert!(labels.contains(&expected.to_string()), "{expected}: {labels:?}");
        }
        let labels =
            contract_completion(r#""types": { "Item": { "tags": "Act|" } }, "x": 1"#);
        assert_eq!(labels, ["Action"]);
        let labels = contract_completion(r#""events": { "Changed": { "id": "in|" } }"#);
        assert_eq!(labels, ["int"]);
        let labels =
            contract_completion(r#""state": { "level": { "type": "fl|" } }"#);
        assert_eq!(labels, ["float"]);
        let labels = contract_completion(r#""state": { "level": { "|" } }"#);
        assert!(labels.contains(&"minimum".to_string()), "{labels:?}");
    }

    #[test]
    fn contract_completion_handles_unicode_fragment_boundaries() {
        let labels = contract_completion(r#""state": { "items": "é|" }"#);
        assert!(labels.contains(&"string".to_string()));
        let labels = contract_completion(r#""state": { "items": "😀in|" }"#);
        assert_eq!(labels, ["int"]);
    }

    #[test]
    fn method_signatures_suggest_types_after_colons_and_arrows() {
        assert_eq!(
            contract_completion(r#""methods": { "go": "|" }"#),
            ["(name: type) -> Result"]
        );
        assert_eq!(
            contract_completion(r#""methods": { "go": "(id: in|" }"#),
            ["int"]
        );
        assert!(
            contract_completion(r#""methods": { "go": "(id: int) -> R|" }"#)
                .contains(&"Result".to_string())
        );
        assert!(contract_completion(r#""methods": { "go": "(i|" }"#).is_empty());
        assert_eq!(
            contract_completion(r#""methods": { "go": { "signature": "(n: Notif|" } }"#),
            ["Notification"]
        );
    }

    #[test]
    fn contract_errors_are_reported_at_the_offending_text() {
        let source = format!(
            "{CONTRACT_PREFIX} \"state\": {{ \"items\": \"Notifcation[]\" }} }} }} }} }}"
        );
        let found = diagnostics(&doc(&source));
        let error = found
            .iter()
            .find(|d| d.code == Some(NumberOrString::String("mesh.manifest.contract".into())))
            .expect("contract diagnostic");
        assert!(error.message.contains("Notifcation"), "{}", error.message);
        let start = crate::util::position_to_offset(&source, error.range.start);
        assert!(source[start..].starts_with("Notifcation"), "{}", &source[start..]);
        let clean = source.replace("Notifcation", "Notification");
        assert!(
            !diagnostics(&doc(&clean))
                .iter()
                .any(|d| d.code == Some(NumberOrString::String("mesh.manifest.contract".into())))
        );
    }

    #[test]
    fn completes_top_level_keys() {
        let labels = complete_at(r#"{ "|" }"#);
        assert!(labels.contains(&"name".to_string()));
        assert!(labels.contains(&"mesh".to_string()));
    }

    #[test]
    fn only_canonical_module_and_bundle_files_are_manifest_documents() {
        for name in [
            "package.json",
            "mesh.toml",
            "bundle.jsonc",
            "extra-bundle.json",
        ] {
            let uri = Url::parse(&format!("file:///m/{name}")).unwrap();
            assert!(
                !is_manifest_uri(&uri),
                "{name} must not receive MESH manifest support"
            );
        }
        for name in ["module.json", "bundle.json"] {
            let uri = Url::parse(&format!("file:///m/{name}")).unwrap();
            assert!(is_manifest_uri(&uri));
        }
    }

    fn bundle(src: &str) -> ManifestDocument {
        ManifestDocument::new(Url::parse("file:///work/bundle.json").unwrap(), src.into())
    }

    #[test]
    fn bundle_keys_and_index_completion_follow_the_distribution_descriptor() {
        let labels = |src: &str| {
            let offset = src.find('|').unwrap();
            let clean = src.replacen('|', "", 1);
            let at = json::offset_to_position(&clean, offset);
            complete(&bundle(&clean), at)
                .into_iter()
                .map(|item| item.label)
                .collect::<Vec<_>>()
        };
        let mut actual = labels(r#"{ "|" }"#);
        let mut known = mesh_core_module::package::bundle_field_names(&[]).unwrap();
        actual.sort();
        known.sort();
        assert_eq!(actual, known);
        assert!(!actual.iter().any(|key| key == "mesh"));
        assert_eq!(labels(r#"{"sources":{"@me/base":{"|"}}}"#), ["index"]);
        assert_eq!(
            labels(r#"{"sources":{"@me/base":{"index":"m|"}}}"#),
            ["mesh"]
        );
    }

    #[test]
    fn bundle_hover_and_runtime_diagnostics_target_the_open_descriptor() {
        let src = r#"{
            "schemaVersion":1, "name":"@me/studio", "version":"1.0.0",
            "modules":["shell","ui/panel"], "shell":"@me/studio-shell",
            "meshApi":">=0.1", "requires":{"@me/base":"^1"},
            "sources":{"@me/base":{"index":"mesh"}}, "preview":["cover.webp"],
            "description":"My desk", "repository":"source", "license":"MIT"
        }"#;
        let document = bundle(src);
        assert_eq!(document.flavor, ManifestFlavor::Bundle);
        let errors = diagnostics(&document);
        assert!(errors.is_empty(), "{errors:?}");
        let at = json::offset_to_position(src, src.find("modules").unwrap() + 1);
        let help = hover(&document, at).unwrap();
        assert!(hover_text(&help).contains("non-overlapping"));
        for (find, replace, key) in [
            ("ui/panel", "shell/nested", "modules"),
            ("@me/studio-shell", "@me/foreign", "shell"),
            ("cover.webp", "../cover.webp", "preview"),
            (">=0.1", ">=999", "meshApi"),
            ("^1", "bad", "requires"),
        ] {
            let text = src.replace(find, replace);
            let errors = diagnostics(&bundle(&text));
            let runtime = errors
                .iter()
                .find(|diagnostic| {
                    diagnostic.code
                        == Some(NumberOrString::String(
                            "mesh.manifest.runtime.bundle".into(),
                        ))
                })
                .unwrap_or_else(|| panic!("expected {key} error: {errors:?}"));
            assert_eq!(
                runtime.range.start,
                json::offset_to_position(&text, text.find(&format!("\"{key}\":")).unwrap())
            );
        }
        let invalid = diagnostics(&bundle(&src.replace("\"license\"", "\"postinstall\"")));
        assert!(
            invalid
                .iter()
                .any(|diagnostic| diagnostic.message.contains("unknown field"))
        );
        let incomplete = bundle(r#"{ "schemaVersion": "#);
        assert_eq!(incomplete.flavor, ManifestFlavor::Bundle);
        let errors = diagnostics(&incomplete);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains("JSON syntax error"));
    }

    #[test]
    fn completes_kind_enum() {
        let labels = complete_at(r#"{ "mesh": { "kind": "|" } }"#);
        assert!(labels.contains(&"ui".to_string()));
        assert!(!labels.contains(&"frontend".to_string()));
        assert!(labels.contains(&"backend".to_string()));
    }

    #[test]
    fn suggests_capabilities_without_requiring() {
        let labels = complete_at(r#"{ "mesh": { "uses": { "capabilities": [ "|" ] } } }"#);
        assert!(labels.contains(&"shell.surface".to_string()));
    }

    #[test]
    fn omits_already_present_keys() {
        let labels = complete_at(r#"{ "name": "x", "|" }"#);
        assert!(!labels.contains(&"name".to_string()));
    }

    #[test]
    fn flags_unknown_property() {
        let src = r#"{ "name": "@x/y", "version": "1.0.0", "mesh": { "apiVersion": "0.1", "kind": "ui", "wat": 1 } }"#;
        let d = diagnostics(&doc(src));
        assert!(
            d.iter()
                .any(|d| d.message.contains("unknown property `wat`"))
        );
    }

    #[test]
    fn contribution_fields_follow_the_runtime_manifest() {
        let src = r#"{ "name": "@x/sk", "version": "1.0.0", "mesh": { "apiVersion": "0.1", "kind": "language-pack", "contributes": { "i18n": [{ "id": "sk", "locale": "sk", "path": "sk.json", "module": "@x/y", "wat": 1 }] } } }"#;
        let unknown = diagnostics(&doc(src))
            .into_iter()
            .map(|d| d.message)
            .filter(|message| message.contains("unknown property"))
            .collect::<Vec<_>>();
        assert_eq!(unknown.len(), 1, "{unknown:#?}");
        assert!(unknown[0].contains("`wat`"));
    }

    #[test]
    fn retired_ui_kinds_report_the_migration() {
        let src = r#"{ "name": "@x/y", "version": "1.0.0", "mesh": { "apiVersion": "0.1", "kind": "frontend" } }"#;
        let d = diagnostics(&doc(src));
        assert!(
            d.iter().any(|d| d.message.contains("merged into \"ui\"")
                && d.message.contains("suggested action")),
            "{d:#?}"
        );
    }

    #[test]
    fn accepts_unicode_escaped_known_manifest_keys() {
        let src = r#"{ "\u006eame": "@x/y", "version": "1.0.0", "mesh": { "apiVersion": "0.1", "kind": "ui" } }"#;
        let d = diagnostics(&doc(src));
        assert!(
            !d.iter()
                .any(|d| d.message.contains("unknown property `name`"))
        );
    }

    #[test]
    fn key_ranges_use_object_keys_instead_of_matching_string_values() {
        let src = r#"{ "description": "mesh", "mesh": {} }"#;
        let range = crate::json::diagnostics::find_key_range(src, "mesh").unwrap();
        let key_start = src.find("\"mesh\":").unwrap();

        assert_eq!(range.start, crate::json::offset_to_position(src, key_start));
        assert_eq!(
            range.end,
            crate::json::offset_to_position(src, key_start + "\"mesh\"".len())
        );
    }

    #[test]
    fn flags_bad_kind() {
        let src = r#"{ "name": "@x/y", "version": "1.0.0", "mesh": { "apiVersion": "0.1", "kind": "frontnd" } }"#;
        let d = diagnostics(&doc(src));
        assert!(d.iter().any(|d| d.message.contains("not a valid value")));
    }

    #[test]
    fn flags_missing_required() {
        let src = r#"{ "name": "@x/y", "mesh": { "kind": "ui" } }"#;
        let d = diagnostics(&doc(src));
        assert!(
            d.iter()
                .any(|d| d.message.contains("missing required property `version`"))
        );
        assert!(
            d.iter()
                .any(|d| d.message.contains("missing required property `apiVersion`"))
        );
    }

    #[test]
    fn accepts_valid_manifest() {
        let src = r#"{ "name": "@x/y", "version": "1.0.0", "mesh": { "apiVersion": "0.1", "kind": "ui", "entry": "src/main.mesh" } }"#;
        let d = diagnostics(&doc(src));
        assert!(d.is_empty(), "expected no diagnostics, got {d:?}");
    }

    #[test]
    fn reports_canonical_runtime_validation_for_module_manifests() {
        let src = r#"{ "name": "@x/y", "version": "1.0.0", "mesh": { "apiVersion": "0.1", "kind": "ui", "entry": "../outside.mesh" } }"#;
        let d = diagnostics(&doc(src));
        let runtime = d
            .iter()
            .find(|diagnostic| diagnostic.source.as_deref() == Some("mesh-runtime"))
            .expect("canonical runtime diagnostic");
        assert!(runtime.message.contains("relative path"));
        assert_eq!(
            runtime.range.start,
            json::offset_to_position(src, src.find("\"entry\"").unwrap())
        );
    }

    #[test]
    fn reports_canonical_runtime_shape_errors() {
        let src = r#"{ "name": "@x/y", "version": "1.0.0", "mesh": { "apiVersion": "0.1", "kind": "ui", "entry": 7 } }"#;
        let d = diagnostics(&doc(src));
        let runtime = d
            .iter()
            .find(|diagnostic| diagnostic.source.as_deref() == Some("mesh-runtime"))
            .expect("canonical runtime shape diagnostic");
        assert!(runtime.message.contains("expected a string"));
        assert!(runtime.range.start.character > src.find("\"entry\"").unwrap() as u32);
    }

    #[test]
    fn reports_canonical_runtime_validation_for_root_configs() {
        let src = r#"{ "mesh": { "schemaVersion": 2 } }"#;
        let root = ManifestDocument::new(
            Url::parse("file:///m/config/module.json").unwrap(),
            src.to_string(),
        );
        let d = diagnostics(&root);
        let runtime = d
            .iter()
            .find(|diagnostic| diagnostic.source.as_deref() == Some("mesh-runtime"))
            .expect("canonical root runtime diagnostic");
        assert!(runtime.message.contains("supported version is 1"));
        assert_eq!(
            runtime.range.start,
            json::offset_to_position(src, src.find("\"schemaVersion\"").unwrap())
        );
    }

    #[test]
    fn preserves_runtime_migration_diagnostic_field_spans() {
        let src = r#"{ "name": "@x/y", "version": "1.0.0", "mesh": { "apiVersion": "0.1", "kind": "ui", "surfaceLayout": { "anchor": "top" } } }"#;
        let d = diagnostics(&doc(src));
        let runtime = d
            .iter()
            .find(|diagnostic| diagnostic.source.as_deref() == Some("mesh-runtime"))
            .expect("canonical migration diagnostic");
        assert!(runtime.message.contains("surfaceLayout"));
        assert!(runtime.message.contains("suggested action"));
        assert_eq!(
            runtime.range.start,
            json::offset_to_position(src, src.find("\"surfaceLayout\"").unwrap())
        );
    }

    #[test]
    fn reports_syntax_error() {
        let src = r#"{ "name": "@x/y" "version": "1.0.0" }"#;
        let d = diagnostics(&doc(src));
        assert_eq!(d.len(), 1);
        assert!(d[0].message.contains("syntax error"));
    }

    #[test]
    fn malformed_text_does_not_select_root_flavor() {
        let src = r#"{ "description": "schemaVersion""#;
        assert_eq!(doc(src).flavor, ManifestFlavor::Module);
    }

    #[test]
    fn type_mismatch_for_object_field() {
        let src = r#"{ "name": "@x/y", "version": "1.0.0", "mesh": "nope" }"#;
        let d = diagnostics(&doc(src));
        assert!(d.iter().any(|d| d.message.contains("expected object")));
    }

    #[test]
    fn install_directory_has_its_own_root_type_and_help() {
        let root = r#"{"mesh":{"installDir":"managed"}}"#;
        assert_eq!(doc(root).flavor, ManifestFlavor::RootConfig);
        let at = json::offset_to_position(root, root.find("installDir").unwrap() + 1);
        let help = hover(&doc(root), at).expect("install directory help");
        assert!(hover_text(&help).contains("writable package directory"));
        let keys = complete_at(r#"{"mesh":{| "modulesDir":"../modules"}}"#);
        assert!(keys.iter().any(|key| key == "installDir"));
        let invalid = doc(r#"{"mesh":{"schemaVersion":1,"installDir":"../modules"}}"#);
        assert!(
            diagnostics(&invalid)
                .iter()
                .any(|d| d.message.contains("contained relative path"))
        );
        let shipped =
            doc(r#"{"mesh":{"schemaVersion":1,"modulesDir":"../modules","installDir":"modules"}}"#);
        assert!(diagnostics(&shipped).is_empty());
    }

    #[test]
    fn distribution_roots_have_typed_paths_and_help() {
        let root = r#"{"mesh":{"readOnlyRoots":["/usr/share/mesh"]}}"#;
        assert_eq!(detect_flavor(root), ManifestFlavor::RootConfig);
        let at = json::offset_to_position(root, root.find("readOnlyRoots").unwrap() + 1);
        let help = hover(&doc(root), at).expect("distribution help");
        assert!(hover_text(&help).contains("read-only"));
        let keys = complete_at(r#"{"mesh":{| "modulesDir":"modules"}}"#);
        assert!(keys.iter().any(|key| key == "readOnlyRoots"));
        let invalid = doc(r#"{"mesh":{"schemaVersion":1,"readOnlyRoots":["relative"]}}"#);
        assert!(
            diagnostics(&invalid)
                .iter()
                .any(|d| d.message.contains("absolute"))
        );
    }

    #[test]
    fn host_presets_have_root_and_composition_field_help() {
        let root = r#"{"mesh":{"host":"@me/linux"}}"#;
        assert_eq!(detect_flavor(root), ManifestFlavor::RootConfig);
        let module = r#"{"mesh":{"kind":"composition","compose":{"defaultHost":"@me/linux"}}}"#;
        assert_eq!(detect_flavor(module), ManifestFlavor::Module);
        for (src, key) in [(root, "host"), (module, "defaultHost")] {
            let at = json::offset_to_position(src, src.find(key).unwrap() + 1);
            let hover = hover(&doc(src), at).expect("host field help");
            assert!(hover_text(&hover).contains("host preset"));
        }
        let root_fields = complete_at(r#"{"mesh":{| "schemaVersion":1}}"#);
        assert!(root_fields.iter().any(|field| field == "host"));
        let fields = complete_at(r#"{"mesh":{"kind":"composition","compose":{|}}}"#);
        assert!(fields.iter().any(|field| field == "defaultHost"));
    }

    #[test]
    fn hovers_a_known_key() {
        let src = r#"{ "mesh": { "kind": "ui" } }"#;
        let position = {
            let offset = src.find("\"kind\"").unwrap() + 2;
            json::offset_to_position(src, offset)
        };
        let hover = hover(&doc(src), position).expect("hover");
        assert!(hover_text(&hover).contains("module role"));
    }
}
