//! Schema-driven diagnostics for JSON documents: syntax, unknown keys, enum
//! violations, missing required fields, and structural type mismatches.
//!
//! Document-specific rules a schema tree cannot express, including canonical
//! runtime validation for manifests, are layered on by the caller.

use jsonc_parser::{ast::Value as JValue, common::Ranged, parse_to_ast};
use tower_lsp::lsp_types::{Diagnostic, DiagnosticSeverity, Range};

use super::schema::{Kind, Node};
use super::{line_col_to_offset, offset_to_position};

/// Validate `source` against `schema`. `origin` is the diagnostic `source`
/// field shown by the editor (`"mesh-manifest"`, `"mesh-settings"`).
///
/// A syntax error is fatal: it is reported alone, because every schema
/// complaint downstream of it would be noise about text the user is still
/// typing.
pub fn check(schema: &Node, source: &str, origin: &str) -> Vec<Diagnostic> {
    if let Err(err) = serde_json::from_str::<serde_json::Value>(source) {
        let offset = line_col_to_offset(source, err.line(), err.column());
        return vec![error_at(
            source,
            offset,
            offset + 1,
            format!("JSON syntax error: {err}"),
            origin,
        )];
    }

    let mut out = Vec::new();
    if let Some(ast) = parse_spanned(source) {
        check_node(source, &ast, schema, origin, &mut out);
    }
    out
}

/// Recursively validate `node` (a JSON AST node) against `schema`.
fn check_node(
    source: &str,
    node: &JValue<'_>,
    schema: &Node,
    origin: &str,
    out: &mut Vec<Diagnostic>,
) {
    match (node, &schema.kind) {
        (JValue::Object(members), Kind::Object(fields)) => {
            // Unknown keys.
            for m in &members.properties {
                match fields.iter().find(|f| f.name == m.name.as_str()) {
                    Some(field) => {
                        check_node(source, &m.value, &field.node, origin, out);
                    }
                    None => out.push(warn(
                        source,
                        m.name.start(),
                        m.name.end(),
                        format!("unknown property `{}`", m.name.as_str()),
                        origin,
                    )),
                }
            }
            // Missing required keys.
            for f in fields.iter().filter(|f| f.required) {
                if !members.properties.iter().any(|m| m.name.as_str() == f.name) {
                    out.push(error_at(
                        source,
                        node.start(),
                        node.start() + 1,
                        format!("missing required property `{}`", f.name),
                        origin,
                    ));
                }
            }
        }
        // An open object's unlisted keys are the user's own vocabulary (module
        // ids, interface ids), so they are described by `other`, not flagged.
        (JValue::Object(members), Kind::OpenObject { fields, other }) => {
            for m in &members.properties {
                let target = fields
                    .iter()
                    .find(|f| f.name == m.name.as_str())
                    .map(|f| &f.node)
                    .unwrap_or(other.as_ref());
                check_node(source, &m.value, target, origin, out);
            }
        }
        (JValue::Object(members), Kind::Map(value)) => {
            for m in &members.properties {
                check_node(source, &m.value, value, origin, out);
            }
        }
        (JValue::Array(elements), Kind::Array(element)) => {
            for e in &elements.elements {
                check_node(source, e, element, origin, out);
            }
        }
        (JValue::StringLit(s), Kind::Enum(values)) => {
            if !values.contains(&s.value.as_ref()) {
                out.push(error_at(
                    source,
                    node.start(),
                    node.end(),
                    format!(
                        "`{}` is not a valid value here (expected one of: {})",
                        s.value,
                        values.join(", ")
                    ),
                    origin,
                ));
            }
        }
        // Suggested-value strings are never validated (extensible vocabulary,
        // or a discovery that cannot see everything the runtime can).
        (JValue::StringLit(_), Kind::Suggest(_) | Kind::SuggestDiscovered(_)) => {}
        // Contract text is checked by the contract compiler, which knows the
        // whole contract; the object form is checked like an object.
        (JValue::StringLit(_), Kind::ContractText { .. }) => {}
        (JValue::Object(members), Kind::ContractText { fields, .. }) if !fields.is_empty() => {
            for m in &members.properties {
                match fields.iter().find(|f| f.name == m.name.as_str()) {
                    Some(field) => check_node(source, &m.value, &field.node, origin, out),
                    None => out.push(warn(
                        source,
                        m.name.start(),
                        m.name.end(),
                        format!("unknown property `{}`", m.name.as_str()),
                        origin,
                    )),
                }
            }
        }
        // Structural mismatches: a container was expected but a scalar appeared
        // (or vice versa). Scalar schema nodes accept any JSON value.
        (actual, expected) => {
            if let Some(msg) = type_mismatch(actual, expected) {
                out.push(error_at(source, node.start(), node.end(), msg, origin));
            }
        }
    }
}

fn type_mismatch(actual: &JValue<'_>, expected: &Kind) -> Option<String> {
    let want = match expected {
        Kind::Object(_) | Kind::OpenObject { .. } | Kind::Map(_) => "object",
        Kind::Array(_) => "array",
        Kind::Enum(_) => "string",
        Kind::ContractText { fields, .. } if fields.is_empty() => "string",
        Kind::ContractText { .. } => "string or object",
        Kind::Suggest(_) | Kind::SuggestDiscovered(_) | Kind::Scalar => return None,
    };
    let got = match actual {
        JValue::Object(_) => "object",
        JValue::Array(_) => "array",
        JValue::StringLit(_) => "string",
        JValue::NumberLit(_) | JValue::BooleanLit(_) | JValue::NullKeyword(_) => return None,
    };
    if want != got {
        Some(format!("expected {want} here, found {got}"))
    } else {
        None
    }
}

pub fn error_at(
    source: &str,
    start: usize,
    end: usize,
    message: String,
    origin: &str,
) -> Diagnostic {
    Diagnostic {
        range: range_at(source, start, end),
        severity: Some(DiagnosticSeverity::ERROR),
        source: Some(origin.to_string()),
        message,
        ..Default::default()
    }
}

pub fn warn(source: &str, start: usize, end: usize, message: String, origin: &str) -> Diagnostic {
    Diagnostic {
        range: range_at(source, start, end),
        severity: Some(DiagnosticSeverity::WARNING),
        source: Some(origin.to_string()),
        message,
        ..Default::default()
    }
}

pub fn range_at(source: &str, start: usize, end: usize) -> Range {
    Range::new(
        offset_to_position(source, start),
        offset_to_position(source, end),
    )
}

/// The range of the first object key whose decoded value is `key`, for
/// diagnostics that belong to a section rather than to one value.
pub fn find_key_range(source: &str, key: &str) -> Option<Range> {
    serde_json::from_str::<serde_json::Value>(source).ok()?;
    let value = parse_spanned(source)?;
    let span = find_key_span(&value, key)?;
    Some(range_at(source, span.start, span.end))
}

// Callers check strict JSON and nesting depth with serde_json before walking
// this tree. Ranges stay attached to their own nodes through nested arrays.
fn parse_spanned(source: &str) -> Option<JValue<'_>> {
    parse_to_ast(source, &Default::default(), &Default::default())
        .ok()?
        .value
}

fn find_key_span(value: &JValue<'_>, key: &str) -> Option<jsonc_parser::common::Range> {
    match value {
        JValue::Object(object) => object.properties.iter().find_map(|property| {
            if property.name.as_str() == key {
                Some(property.name.range())
            } else {
                find_key_span(&property.value, key)
            }
        }),
        JValue::Array(array) => array
            .elements
            .iter()
            .find_map(|value| find_key_span(value, key)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_manifests_report_only_the_strict_syntax_error() {
        let schema = Node {
            doc: String::new(),
            type_hint: String::new(),
            kind: Kind::Object(vec![]),
        };
        for source in [r#"{"mesh": [],}"#, r#"{"mesh": /* value */ {}}"#, r#"{"mesh": [}"#] {
            let error = serde_json::from_str::<serde_json::Value>(source).unwrap_err();
            let diagnostics = check(&schema, source, "mesh-manifest");
            assert_eq!(diagnostics.len(), 1);
            assert_eq!(diagnostics[0].message, format!("JSON syntax error: {error}"));
            assert_eq!(find_key_range(source, "mesh"), None);
        }
    }

    #[test]
    fn nested_arrays_keep_key_ranges_after_empty_containers() {
        let source = r#"{"items":[[],[{},{"x":[]}],[{"\u006bey":"🦊"}]]}"#;
        let key = r#""\u006bey""#;
        let start = source.find(key).unwrap();
        assert_eq!(
            find_key_range(source, "key"),
            Some(range_at(source, start, start + key.len()))
        );
        let node = |kind| Node {
            doc: String::new(),
            type_hint: String::new(),
            kind,
        };
        let row = node(Kind::Object(vec![]));
        let table = node(Kind::Array(Box::new(node(Kind::Array(Box::new(row))))));
        let schema = node(Kind::Map(Box::new(table)));
        let diagnostics = check(&schema, source, "mesh-manifest");
        assert_eq!(diagnostics.len(), 2);
        assert_eq!(
            diagnostics[1].range,
            range_at(source, start, start + key.len())
        );
    }
}
