use mesh_core_component::parser::ParseError;
use mesh_core_elements::{BASE_ELEMENT_FIELDS, element_contract_for_tag, element_type_for_tag};
use tower_lsp::lsp_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Range};

use crate::document::{Document, ElementRefAliasTarget, ScriptMemberAccess};

pub fn from_document(doc: &Document) -> Vec<Diagnostic> {
    from_document_with_local_tokens(doc, &[])
}

pub fn from_document_with_local_tokens(doc: &Document, local_tokens: &[String]) -> Vec<Diagnostic> {
    from_document_with_theme_context(doc, local_tokens, false)
}

pub fn from_document_with_theme_context(
    doc: &Document,
    local_tokens: &[String],
    independent: bool,
) -> Vec<Diagnostic> {
    let mut diagnostics = doc
        .parse_error
        .as_ref()
        .map(|error| diagnostics_from_error(error, &doc.source))
        .unwrap_or_default();
    diagnostics.extend(diagnostics_from_script_refs(doc));
    diagnostics.extend(diagnostics_from_quoted_expression_attrs(doc));
    diagnostics.extend(diagnostics_from_unsupported_attributes(doc));
    if let Some(component) = &doc.parsed {
        diagnostics.extend(
            mesh_core_component::component_accessibility_lints(component)
                .into_iter()
                .map(|lint| Diagnostic {
                    range: byte_range_to_lsp_range(&doc.source, lint.span.start, lint.span.end),
                    severity: Some(DiagnosticSeverity::WARNING),
                    message: lint.message,
                    source: Some("mesh-tools-lsp".into()),
                    code: Some(NumberOrString::String(format!(
                        "mesh.accessibility.{}",
                        lint.rule
                    ))),
                    ..Default::default()
                }),
        );
        if !independent {
            diagnostics.extend(mesh_core_component::component_color_literals(component, &doc.source).into_iter().map(|literal| Diagnostic {
                range: byte_range_to_lsp_range(&doc.source, literal.span.start, literal.span.end),
                severity: Some(DiagnosticSeverity::WARNING),
                message: format!("Literal colour '{}' does not follow the active theme. Use a theme token, add a trailing /* mesh-allow-literal */ comment for a fixed colour, or declare mesh.theme.independent.", literal.value),
                source: Some("mesh-tools-lsp".into()),
                code: Some(NumberOrString::String("mesh.theme.hardcoded_color_in_component_style".into())),
                ..Default::default()
            }));
        }

        diagnostics.extend(mesh_core_component::unknown_theme_token_reads(component, &doc.source, local_tokens).into_iter().map(|read| Diagnostic {
            range: byte_range_to_lsp_range(&doc.source, read.span.start, read.span.end),
            severity: Some(DiagnosticSeverity::WARNING),
            message: format!("Token '{}' is outside semantic token contract {}. Declare it in mesh.theme.tokens with a default built from contract roles, use a token family module, or declare a local custom property.", read.name, mesh_core_theme::SEMANTIC_TOKEN_CONTRACT_VERSION),
            source: Some("mesh-tools-lsp".into()),
            code: Some(NumberOrString::String("mesh.theme.unknown_semantic_token".into())),
            ..Default::default()
        }));
    }
    diagnostics
}

fn diagnostics_from_error(err: &ParseError, source: &str) -> Vec<Diagnostic> {
    let (message, severity) = match err {
        ParseError::UnclosedBlock { tag, .. } => {
            (format!("Unclosed block <{tag}>"), DiagnosticSeverity::ERROR)
        }
        ParseError::UnexpectedClose { tag, .. } => (
            format!("Unexpected closing tag </{tag}>"),
            DiagnosticSeverity::ERROR,
        ),
        ParseError::MissingRequiredBlock { name, .. } => (
            format!("Missing required block <{name}>"),
            DiagnosticSeverity::ERROR,
        ),
        ParseError::DuplicateBlock { name, .. } => (
            format!("Duplicate block <{name}>"),
            DiagnosticSeverity::ERROR,
        ),
        ParseError::InvalidBlockAttributes { name, message, .. } => (
            format!("Block <{name}> attributes: {message}"),
            DiagnosticSeverity::ERROR,
        ),
        ParseError::UnsupportedScriptLanguage { language, .. } => (
            format!("Unsupported script language `{language}`; expected `luau`, `js`, or `ts`"),
            DiagnosticSeverity::ERROR,
        ),
        ParseError::UnexpectedTopLevelContent { message, .. }
        | ParseError::MalformedTopLevelBlock { message, .. } => {
            (message.clone(), DiagnosticSeverity::ERROR)
        }
        ParseError::InvalidTemplate { message, .. } => (
            format!("Template error: {message}"),
            DiagnosticSeverity::ERROR,
        ),
        ParseError::InvalidStyle { message, .. } => {
            (format!("Style error: {message}"), DiagnosticSeverity::ERROR)
        }
        ParseError::InvalidProps { message, .. } => {
            (format!("Props error: {message}"), DiagnosticSeverity::ERROR)
        }
        ParseError::InvalidSemantics { message, .. } => (
            format!("Component semantic error: {message}"),
            DiagnosticSeverity::ERROR,
        ),
        ParseError::InvalidI18n { message, .. } => {
            (format!("i18n error: {message}"), DiagnosticSeverity::ERROR)
        }
        ParseError::InvalidImport { message, .. } => (
            format!("Import error: {message}"),
            DiagnosticSeverity::ERROR,
        ),
        ParseError::UnknownBlock { name, .. } => (
            format!("Unknown block <{name}>"),
            DiagnosticSeverity::WARNING,
        ),
    };

    let span = err.span();
    vec![Diagnostic {
        range: byte_range_to_lsp_range(source, span.start, span.end),
        severity: Some(severity),
        message,
        source: Some("mesh-tools-lsp".to_string()),
        code: Some(NumberOrString::String(format!(
            "mesh.parse.{}",
            err.category().as_str()
        ))),
        ..Default::default()
    }]
}

fn diagnostics_from_script_refs(doc: &Document) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for access in &doc.script_member_accesses {
        if let Some(element_ref) = resolve_element_ref_access(doc, access) {
            let field_index = if access.path[0] == "refs" { 2 } else { 1 };
            if access.path.len() <= field_index {
                continue;
            }
            let field_name = &access.path[field_index];
            if !element_field_exists(&element_ref.tag, field_name) {
                diagnostics.push(Diagnostic {
                    range: byte_range_to_lsp_range(
                        &doc.source,
                        access.spans[field_index].start,
                        access.spans[field_index].end,
                    ),
                    severity: Some(DiagnosticSeverity::WARNING),
                    message: format!(
                        "`{}` does not expose field `{field_name}`",
                        element_ref.element_type
                    ),
                    source: Some("mesh-tools-lsp".to_string()),
                    code: Some(NumberOrString::String(
                        "mesh.script.unknown_member".to_string(),
                    )),
                    ..Default::default()
                });
            }
        } else if access.path.first().is_some_and(|root| root == "refs") && access.path.len() >= 2 {
            let ref_name = &access.path[1];
            diagnostics.push(Diagnostic {
                range: byte_range_to_lsp_range(
                    &doc.source,
                    access.spans[1].start,
                    access.spans[1].end,
                ),
                severity: Some(DiagnosticSeverity::WARNING),
                message: format!(
                    "Unknown element ref `refs.{ref_name}`. Add `ref=\"{ref_name}\"` to a template element."
                ),
                source: Some("mesh-tools-lsp".to_string()),
                code: Some(NumberOrString::String("mesh.script.unknown_ref".to_string())),
                ..Default::default()
            });
        }
    }

    diagnostics
}

fn resolve_element_ref_access<'a>(
    doc: &'a Document,
    access: &ScriptMemberAccess,
) -> Option<&'a crate::document::ElementRef> {
    let element_ref = if access.path.first().is_some_and(|root| root == "refs") {
        let ref_name = access.path.get(1)?;
        doc.element_refs
            .iter()
            .find(|element_ref| element_ref.name == *ref_name)?
    } else {
        let alias = doc
            .element_ref_aliases
            .iter()
            .find(|alias| alias.alias == access.path[0])?;
        let ElementRefAliasTarget::Ref(ref_name) = &alias.target else {
            return None;
        };
        doc.element_refs
            .iter()
            .find(|element_ref| element_ref.name == *ref_name)?
    };
    Some(element_ref)
}

fn diagnostics_from_quoted_expression_attrs(doc: &Document) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    if let Some(template) = doc.parsed.as_ref().and_then(|file| file.template.as_ref()) {
        for node in &template.root {
            collect_quoted_expression_attrs(node, &doc.source, &mut diagnostics);
        }
    }
    diagnostics
}

fn collect_quoted_expression_attrs(
    node: &mesh_core_component::template::TemplateNode,
    source: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    use mesh_core_component::template::TemplateNode;

    let (attributes, children) = match node {
        TemplateNode::Element(element) => (&element.attributes, &element.children),
        TemplateNode::Component(component) => (&component.props, &component.children),
        TemplateNode::If(if_node) => {
            for child in &if_node.then_children {
                collect_quoted_expression_attrs(child, source, diagnostics);
            }
            for child in &if_node.else_children {
                collect_quoted_expression_attrs(child, source, diagnostics);
            }
            return;
        }
        TemplateNode::For(for_node) => {
            for child in &for_node.children {
                collect_quoted_expression_attrs(child, source, diagnostics);
            }
            return;
        }
        TemplateNode::Slot(slot) => {
            for child in &slot.children {
                collect_quoted_expression_attrs(child, source, diagnostics);
            }
            return;
        }
        TemplateNode::Text(_) | TemplateNode::Expr(_) => return,
    };

    for attribute in attributes {
        if !attribute.quoted_expression {
            continue;
        }
        let Some(span) = attribute.span else {
            continue;
        };
        diagnostics.push(Diagnostic {
            range: byte_range_to_lsp_range(source, span.start, span.end),
            severity: Some(DiagnosticSeverity::WARNING),
            message: "Quoted expression attribute can be written as `attr={expr}` instead of `attr=\"{expr}\"`.".to_string(),
            source: Some("mesh-tools-lsp".to_string()),
            code: Some(NumberOrString::String(
                "mesh.template.quoted_expression".to_string(),
            )),
            ..Default::default()
        });
    }
    for child in children {
        collect_quoted_expression_attrs(child, source, diagnostics);
    }
}

/// The compiler rejects an attribute the element contract and the core
/// property vocabulary do not declare; report it in the editor at the same span.
fn diagnostics_from_unsupported_attributes(doc: &Document) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    if let Some(template) = doc.parsed.as_ref().and_then(|file| file.template.as_ref()) {
        collect_unsupported_attributes(&template.root, &doc.source, &mut diagnostics);
    }
    diagnostics
}

fn collect_unsupported_attributes(
    nodes: &[mesh_core_component::template::TemplateNode],
    source: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    use mesh_core_component::template::TemplateNode;

    for node in nodes {
        match node {
            TemplateNode::Element(element) => {
                for attribute in &element.attributes {
                    let (Some(span), Some(problem)) = (
                        attribute.span,
                        mesh_core_elements::unsupported_attribute(&element.tag, &attribute.name),
                    ) else {
                        continue;
                    };
                    diagnostics.push(Diagnostic {
                        range: byte_range_to_lsp_range(source, span.start, span.end),
                        severity: Some(DiagnosticSeverity::ERROR),
                        message: format!("{}. {}", problem.message, problem.action),
                        source: Some("mesh-tools-lsp".to_string()),
                        code: Some(NumberOrString::String(
                            "mesh.template.unsupported_attribute".to_string(),
                        )),
                        ..Default::default()
                    });
                }
                collect_unsupported_attributes(&element.children, source, diagnostics);
            }
            TemplateNode::Component(component) => {
                collect_unsupported_attributes(&component.children, source, diagnostics)
            }
            TemplateNode::If(if_node) => {
                collect_unsupported_attributes(&if_node.then_children, source, diagnostics);
                collect_unsupported_attributes(&if_node.else_children, source, diagnostics);
            }
            TemplateNode::For(for_node) => {
                collect_unsupported_attributes(&for_node.children, source, diagnostics)
            }
            TemplateNode::Slot(slot) => {
                collect_unsupported_attributes(&slot.children, source, diagnostics)
            }
            TemplateNode::Text(_) | TemplateNode::Expr(_) => {}
        }
    }
}

fn element_field_exists(tag: &str, field_name: &str) -> bool {
    // The runtime answers these for every ref, mounted or not, before it
    // consults the element's fields.
    if matches!(field_name, "present" | "exists" | "name") {
        return true;
    }
    let type_def = element_type_for_tag(tag);
    BASE_ELEMENT_FIELDS
        .iter()
        .chain(type_def.fields.iter())
        .any(|field| field.name == field_name)
        || element_contract_for_tag(tag).is_some_and(|contract| {
            contract.attributes.iter().any(|attribute| {
                crate::analyzer::script::is_script_member_attribute(attribute.name)
                    && (attribute.name == field_name
                        || crate::analyzer::script::attribute_member_name(attribute.name)
                            == field_name)
            })
        })
}

fn byte_range_to_lsp_range(source: &str, start: usize, end: usize) -> Range {
    Range {
        start: crate::util::offset_to_position(source, start),
        end: crate::util::offset_to_position(source, end),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower_lsp::lsp_types::Position;
    use tower_lsp::lsp_types::Url;

    #[test]
    fn fixed_colour_warnings_have_ranges_and_honour_independence() {
        let source = "<template><text>Žltá</text></template>\n<style>.box { color: red; background: #fff; /* mesh-allow-literal */ }</style>";
        let doc = Document::new(
            Url::parse("file:///tmp/colours.mesh").unwrap(),
            source.into(),
        );
        let warnings = from_document(&doc);
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        let warning = &warnings[0];
        let offset = source.find("red;").unwrap();
        assert_eq!(
            warning.range,
            byte_range_to_lsp_range(source, offset, offset + 3)
        );
        assert_eq!(warning.severity, Some(DiagnosticSeverity::WARNING));
        assert_eq!(
            warning.code,
            Some(NumberOrString::String(
                "mesh.theme.hardcoded_color_in_component_style".into()
            ))
        );
        assert!(from_document_with_theme_context(&doc, &[], true).is_empty());
    }

    #[test]
    fn unsupported_script_language_lists_frontend_runtimes() {
        let doc = Document::new(
            Url::parse("file:///main.mesh").unwrap(),
            r#"<template><box/></template><script lang="python"></script>"#.into(),
        );
        let diagnostics = from_document(&doc);
        assert!(diagnostics.iter().any(|d| d.message.contains("`luau`, `js`, or `ts`")));
    }

    #[test]
    fn semantic_token_warnings_share_css_and_script_contracts() {
        let source = r#"<template><box/></template>
<style>.box { --local: 2px; width: var(--local); color: var(--color-typo); padding: var(--spacing-md); }</style>
<script lang="luau">
local theme = require("mesh.theme")
local value = theme.token("color.script-typo")
local private = theme.token("@alice/widget.color.custom")
local text = 'mesh.theme.token("color.fake")'
</script>"#;
        let doc = Document::new(
            Url::parse("file:///tmp/tokens.mesh").unwrap(),
            source.into(),
        );
        let diagnostics = from_document(&doc);
        let warnings = diagnostics
            .iter()
            .filter(|diagnostic| {
                diagnostic.code
                    == Some(NumberOrString::String(
                        "mesh.theme.unknown_semantic_token".into(),
                    ))
            })
            .collect::<Vec<_>>();
        assert_eq!(warnings.len(), 2, "{diagnostics:#?}");
        assert!(
            warnings
                .iter()
                .all(|diagnostic| diagnostic.severity == Some(DiagnosticSeverity::WARNING))
        );
        let scoped = from_document_with_local_tokens(
            &doc,
            &["color.typo".into(), "color.script-typo".into()],
        );
        assert!(!scoped.iter().any(|diagnostic| diagnostic.code
            == Some(NumberOrString::String(
                "mesh.theme.unknown_semantic_token".into()
            ))));
    }

    #[test]
    fn warns_for_unknown_refs_and_invalid_element_fields() {
        let source = r#"
<template>
  <icon ref="batteryIcon" name="battery-full" />
</template>

<script lang="luau">
local ok = refs.batteryIcon.name
local missing = refs.notReal.width
local invalid = refs.batteryIcon.value
</script>
"#;
        let doc = Document::new(
            Url::parse("file:///tmp/battery-button.mesh").unwrap(),
            source.to_string(),
        );

        let diagnostics = from_document(&doc);

        assert_eq!(diagnostics.len(), 2);
        assert!(
            diagnostics[0]
                .message
                .contains("Unknown element ref `refs.notReal`")
        );
        assert!(
            diagnostics[1]
                .message
                .contains("`IconElement` does not expose field `value`")
        );
    }

    #[test]
    fn uses_luau_ast_for_refs_and_keeps_secondary_diagnostics_after_parse_errors() {
        let source = r#"
<template><icon ref="known" /></template>
<script lang="luau">
-- refs.fake.value
local documentation = "refs.fake.value"
local missing = refs.not_real.width
function unfinished(
"#;
        let doc = Document::new(Url::parse("file:///test.mesh").unwrap(), source.into());

        assert!(
            doc.parsed.is_some(),
            "partial component AST should be retained"
        );
        let diagnostics = from_document(&doc);
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("Unclosed block <script>"))
        );
        assert_eq!(
            diagnostics
                .iter()
                .filter(|diagnostic| diagnostic
                    .message
                    .contains("Unknown element ref `refs.not_real`"))
                .count(),
            1
        );
        assert!(
            !diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("fake"))
        );
    }

    #[test]
    fn bind_this_element_allows_attribute_member_aliases() {
        let source = r#"
<template>
  <popover bind:this={popover} aria-label="Audio controls" />
</template>
<script lang="luau">
popover.ariaLabel
popover.notReal
</script>
"#;
        let doc = Document::new(Url::parse("file:///test.mesh").unwrap(), source.to_string());
        let diags = from_document(&doc);
        assert!(
            !diags.iter().any(|diag| diag.message.contains("ariaLabel")),
            "ariaLabel should resolve as aria-label attribute"
        );
        assert!(
            diags.iter().any(|diag| diag.message.contains("notReal")),
            "unknown direct bind:this member should be diagnosed"
        );
    }

    #[test]
    fn recovers_template_refs_while_a_child_tag_is_unclosed() {
        let source = r#"
<template><icon ref="known">
</template>
<script lang="luau">
local missing = refs.not_real.width
</script>
"#;
        let doc = Document::new(Url::parse("file:///test.mesh").unwrap(), source.into());

        assert!(doc.parsed.is_some());
        assert_eq!(doc.element_refs.len(), 1);
        let diagnostics = from_document(&doc);
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("Template error:"))
        );
        assert!(diagnostics.iter().any(|diagnostic| {
            diagnostic
                .message
                .contains("Unknown element ref `refs.not_real`")
        }));
    }

    #[test]
    fn ref_presence_guards_are_known_members() {
        let source = "<template><input ref=\"field\" /></template>\n<script lang=\"luau\">\nlocal field = refs.field\nif field.present and refs.field.exists then print(field.name, field.bogus) end\n</script>\n";
        let doc = Document::new(Url::parse("file:///test.mesh").unwrap(), source.into());
        let messages: Vec<_> = from_document(&doc)
            .into_iter()
            .filter(|diagnostic| {
                diagnostic.code
                    == Some(NumberOrString::String("mesh.script.unknown_member".into()))
            })
            .map(|diagnostic| diagnostic.message)
            .collect();

        assert_eq!(messages.len(), 1, "{messages:?}");
        assert!(messages[0].contains("`bogus`"), "{messages:?}");
    }

    #[test]
    fn warns_for_quoted_expression_attrs() {
        let source = r#"
<template>
  <button title="{t('nav.open')}" class="chip {active}" onclick="{onTap}" />
</template>

<script lang="luau">
function onTap() end
</script>
"#;
        let doc = Document::new(Url::parse("file:///test.mesh").unwrap(), source.to_string());
        let diags = from_document(&doc);

        let messages = diags
            .iter()
            .filter(|diag| diag.message.contains("Quoted expression attribute"))
            .count();
        assert_eq!(messages, 2);
    }

    #[test]
    fn reports_unsupported_element_attributes_as_errors() {
        let source = "<template>\n  <box>\n    <text colour=\"red\" hidden=\"true\" data-x=\"1\">hi</text>\n  </box>\n</template>\n";
        let doc = Document::new(Url::parse("file:///test.mesh").unwrap(), source.to_string());
        let diags: Vec<_> = from_document(&doc)
            .into_iter()
            .filter(|diag| {
                diag.code
                    == Some(NumberOrString::String(
                        "mesh.template.unsupported_attribute".into(),
                    ))
            })
            .collect();

        assert_eq!(diags.len(), 1, "{diags:#?}");
        assert_eq!(diags[0].severity, Some(DiagnosticSeverity::ERROR));
        assert_eq!(diags[0].range.start.line, 2);
        assert!(diags[0].message.contains("unsupported attribute 'colour' on <text>"));
    }

    #[test]
    fn source_spans_convert_utf8_bytes_to_utf16_ranges() {
        let source = "é😀x\n";
        let range = byte_range_to_lsp_range(source, 6, 7);

        assert_eq!(range.start, Position::new(0, 3));
        assert_eq!(range.end, Position::new(0, 4));
    }

    #[test]
    fn parse_diagnostics_preserve_their_category_code() {
        let source = "<template><text /></template>\n<style>oops</style>";
        let doc = Document::new(Url::parse("file:///test.mesh").unwrap(), source.into());
        let diagnostics = from_document(&doc);

        assert_eq!(diagnostics.len(), 1);
        assert_eq!(
            diagnostics[0].code,
            Some(NumberOrString::String("mesh.parse.style".to_string()))
        );
        assert!(diagnostics[0].range.start.line > 0);
    }
}
