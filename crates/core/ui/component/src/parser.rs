/// Parser for `.mesh` single-file components.
///
/// Parses the source into validated top-level blocks (`<template>`, `<script>`, `<style>`,
mod brace;
mod handler;
mod luau_literal;
mod markup;
mod props;
mod script;
mod semantic;
mod styles;

use crate::{
    BlockAttribute, ComponentBlock, ComponentFile, ComponentImportTarget, ParseDiagnosticCategory,
    SourceSpan,
};
pub use markup::is_event_attribute;
use props::parse_props_at;
use script::parse_script;
pub use script::{referenced_identifiers, split_module_path};
pub(crate) use script::string_calls_in_expression;
use std::collections::{HashMap, HashSet};
use styles::parse_style;

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("unclosed block <{tag}> at {span:?}")]
    UnclosedBlock { tag: String, span: SourceSpan },

    #[error("unexpected closing tag </{tag}> at {span:?}")]
    UnexpectedClose { tag: String, span: SourceSpan },

    #[error("missing required block <{name}>")]
    MissingRequiredBlock { name: String, span: SourceSpan },

    #[error("duplicate block <{name}> at {span:?}")]
    DuplicateBlock { name: String, span: SourceSpan },

    #[error("invalid attributes on <{name}> at {span:?}: {message}")]
    InvalidBlockAttributes {
        name: String,
        message: String,
        span: SourceSpan,
    },

    #[error("unsupported script language `{language}` at {span:?}; expected `luau`, `js`, or `ts`")]
    UnsupportedScriptLanguage { language: String, span: SourceSpan },

    #[error("unexpected top-level content at {span:?}: {message}")]
    UnexpectedTopLevelContent { message: String, span: SourceSpan },

    #[error("malformed top-level block at {span:?}: {message}")]
    MalformedTopLevelBlock { message: String, span: SourceSpan },

    #[error("invalid template syntax at {span:?}: {message}")]
    InvalidTemplate { message: String, span: SourceSpan },

    #[error("invalid style syntax at {span:?}: {message}")]
    InvalidStyle { message: String, span: SourceSpan },

    #[error("invalid props block at {span:?}: {message}")]
    InvalidProps { message: String, span: SourceSpan },

    #[error("invalid component semantics at {span:?}: {message}")]
    InvalidSemantics { message: String, span: SourceSpan },

    #[error("invalid i18n block at {span:?}: {message}")]
    InvalidI18n { message: String, span: SourceSpan },

    #[error("invalid import at {span:?}: {message}")]
    InvalidImport { message: String, span: SourceSpan },

    #[error("unknown block <{name}> at {span:?}")]
    UnknownBlock { name: String, span: SourceSpan },
}

impl ParseError {
    /// Return the stable category retained by compiler and editor adapters.
    pub const fn category(&self) -> ParseDiagnosticCategory {
        match self {
            Self::UnclosedBlock { .. }
            | Self::UnexpectedClose { .. }
            | Self::MissingRequiredBlock { .. }
            | Self::DuplicateBlock { .. }
            | Self::InvalidBlockAttributes { .. }
            | Self::UnsupportedScriptLanguage { .. }
            | Self::UnexpectedTopLevelContent { .. }
            | Self::MalformedTopLevelBlock { .. }
            | Self::UnknownBlock { .. } => ParseDiagnosticCategory::Syntax,
            Self::InvalidTemplate { .. } => ParseDiagnosticCategory::Template,
            Self::InvalidStyle { .. } => ParseDiagnosticCategory::Style,
            Self::InvalidProps { .. } => ParseDiagnosticCategory::Props,
            Self::InvalidSemantics { .. } => ParseDiagnosticCategory::Semantics,
            Self::InvalidI18n { .. } => ParseDiagnosticCategory::I18n,
            Self::InvalidImport { .. } => ParseDiagnosticCategory::Import,
        }
    }

    /// The source range owned by the diagnostic. A missing template has no
    /// offending token and is intentionally represented by an empty range.
    pub fn span(&self) -> SourceSpan {
        match self {
            Self::MissingRequiredBlock { span, .. } => *span,
            Self::UnclosedBlock { span, .. }
            | Self::UnexpectedClose { span, .. }
            | Self::DuplicateBlock { span, .. }
            | Self::InvalidBlockAttributes { span, .. }
            | Self::UnsupportedScriptLanguage { span, .. }
            | Self::UnexpectedTopLevelContent { span, .. }
            | Self::MalformedTopLevelBlock { span, .. }
            | Self::InvalidTemplate { span, .. }
            | Self::InvalidStyle { span, .. }
            | Self::InvalidProps { span, .. }
            | Self::InvalidSemantics { span, .. }
            | Self::InvalidI18n { span, .. }
            | Self::InvalidImport { span, .. }
            | Self::UnknownBlock { span, .. } => *span,
        }
    }

    /// Rebase a parser-local span into the owning component source.
    pub(crate) fn with_base(self, base: usize) -> Self {
        self.map_span(|span| SourceSpan::new(base + span.start, base + span.end))
    }

    fn map_span(self, map: impl Fn(SourceSpan) -> SourceSpan) -> Self {
        match self {
            Self::UnclosedBlock { tag, span } => Self::UnclosedBlock {
                tag,
                span: map(span),
            },
            Self::UnexpectedClose { tag, span } => Self::UnexpectedClose {
                tag,
                span: map(span),
            },
            Self::MissingRequiredBlock { name, span } => Self::MissingRequiredBlock {
                name,
                span: map(span),
            },
            Self::DuplicateBlock { name, span } => Self::DuplicateBlock {
                name,
                span: map(span),
            },
            Self::InvalidBlockAttributes {
                name,
                message,
                span,
            } => Self::InvalidBlockAttributes {
                name,
                message,
                span: map(span),
            },
            Self::UnsupportedScriptLanguage { language, span } => Self::UnsupportedScriptLanguage {
                language,
                span: map(span),
            },
            Self::UnexpectedTopLevelContent { message, span } => Self::UnexpectedTopLevelContent {
                message,
                span: map(span),
            },
            Self::MalformedTopLevelBlock { message, span } => Self::MalformedTopLevelBlock {
                message,
                span: map(span),
            },
            Self::InvalidTemplate { message, span } => Self::InvalidTemplate {
                message,
                span: map(span),
            },
            Self::InvalidStyle { message, span } => Self::InvalidStyle {
                message,
                span: map(span),
            },
            Self::InvalidProps { message, span } => Self::InvalidProps {
                message,
                span: map(span),
            },
            Self::InvalidSemantics { message, span } => Self::InvalidSemantics {
                message,
                span: map(span),
            },
            Self::InvalidI18n { message, span } => Self::InvalidI18n {
                message,
                span: map(span),
            },
            Self::InvalidImport { message, span } => Self::InvalidImport {
                message,
                span: map(span),
            },
            Self::UnknownBlock { name, span } => Self::UnknownBlock {
                name,
                span: map(span),
            },
        }
    }
}

/// Parses and validates a component.
///
/// Returns an owned copy of the shared parse from [`parse_component_shared`].
pub fn parse_component(source: &str) -> Result<ComponentFile, ParseError> {
    parse_component_shared(source).map(std::sync::Arc::unwrap_or_clone)
}

/// Parses and validates a component, sharing the result with every other
/// caller that parses the same source text.
///
/// Parsing is pure, so successful results are memoized on the full source text
/// (hashed, then compared for equality, never trusted on the hash alone). A
/// graph load, the frontend compiler and the diagnostics scans parse the same
/// unchanged sources repeatedly, and a hot reload re-reads all of them. The
/// memo and the compiled catalog hold the same allocation.
pub fn parse_component_shared(source: &str) -> Result<std::sync::Arc<ComponentFile>, ParseError> {
    static MEMO: std::sync::Mutex<Option<ParseMemo>> = std::sync::Mutex::new(None);

    if source.len() > PARSE_MEMO_MAX_SOURCE {
        return parse_component_impl(source, true, false)
            .map(|(component, _)| std::sync::Arc::new(component));
    }
    parse_component_memoized(&MEMO, source)
}

/// Sources above this size are parsed without being retained.
const PARSE_MEMO_MAX_SOURCE: usize = 1 << 20;
/// One generation of retained results is bounded in count and source bytes.
/// Two are kept, so a graph pass over more sources than one generation holds
/// still finds the previous pass's results.
const PARSE_MEMO_GENERATION_ENTRIES: usize = 2048;
const PARSE_MEMO_GENERATION_BYTES: usize = 4 << 20;

type ParseMemoBucket = Vec<(std::sync::Arc<str>, std::sync::Arc<ComponentFile>)>;

#[derive(Default)]
struct ParseMemoGeneration {
    entries: std::collections::HashMap<u64, ParseMemoBucket>,
    entry_count: usize,
    bytes: usize,
}

impl ParseMemoGeneration {
    fn take(&mut self, hash: u64, source: &str) -> Option<(std::sync::Arc<str>, std::sync::Arc<ComponentFile>)> {
        let bucket = self.entries.get_mut(&hash)?;
        let index = bucket.iter().position(|(text, _)| &**text == source)?;
        self.entry_count -= 1;
        self.bytes -= source.len();
        Some(bucket.swap_remove(index))
    }
}

#[derive(Default)]
struct ParseMemo {
    current: ParseMemoGeneration,
    previous: ParseMemoGeneration,
    hasher: std::collections::hash_map::RandomState,
}

impl ParseMemo {
    fn get(&mut self, source: &str) -> Option<std::sync::Arc<ComponentFile>> {
        use std::hash::BuildHasher;
        let hash = self.hasher.hash_one(source);
        if let Some((_, component)) = self
            .current
            .entries
            .get(&hash)
            .and_then(|bucket| bucket.iter().find(|(text, _)| &**text == source))
        {
            return Some(component.clone());
        }
        let (text, component) = self.previous.take(hash, source)?;
        self.insert(text, component.clone());
        Some(component)
    }

    fn insert(&mut self, source: std::sync::Arc<str>, component: std::sync::Arc<ComponentFile>) {
        use std::hash::BuildHasher;
        if self.current.entry_count >= PARSE_MEMO_GENERATION_ENTRIES
            || self.current.bytes + source.len() > PARSE_MEMO_GENERATION_BYTES
        {
            self.previous = std::mem::take(&mut self.current);
        }
        let hash = self.hasher.hash_one(&*source);
        self.current.entry_count += 1;
        self.current.bytes += source.len();
        self.current
            .entries
            .entry(hash)
            .or_default()
            .push((source, component));
    }
}

fn parse_component_memoized(
    memo: &std::sync::Mutex<Option<ParseMemo>>,
    source: &str,
) -> Result<std::sync::Arc<ComponentFile>, ParseError> {
    if let Ok(mut guard) = memo.lock()
        && let Some(component) = guard.get_or_insert_default().get(source)
    {
        return Ok(component);
    }
    let component = std::sync::Arc::new(parse_component_impl(source, true, false)?.0);
    if let Ok(mut guard) = memo.lock() {
        guard
            .get_or_insert_default()
            .insert(std::sync::Arc::from(source), component.clone());
    }
    Ok(component)
}

/// Parse the structural component tree for editor tooling while allowing
/// incomplete cross-block references to remain available for completion.
///
/// Compiler and runtime callers must use [`parse_component`], which runs the
/// semantic contract pass before accepting the component.
pub fn parse_component_for_tooling(source: &str) -> Result<ComponentFile, ParseError> {
    parse_component_impl(source, false, true).map(|(component, _)| component)
}

/// Parse for an editor in one pass: the component a tooling parse recovers,
/// and the error [`parse_component`] rejects the source with, if any.
///
/// Nothing is memoized, because an editor sends a new text on every keystroke.
pub fn parse_component_for_editor(source: &str) -> (Option<ComponentFile>, Option<ParseError>) {
    match parse_component_impl(source, true, true) {
        Ok((component, error)) => (Some(component), error),
        Err(error) => (None, Some(error)),
    }
}

/// Without `recover`, returns the first error. With it, each stage that fails
/// falls back to what tooling can keep, and the first error comes back beside
/// the component: stages before it saw the same input a strict parse sees, so
/// it is the error a strict parse returns.
fn parse_component_impl(
    source: &str,
    validate_semantics: bool,
    recover: bool,
) -> Result<(ComponentFile, Option<ParseError>), ParseError> {
    let mut first_error = None;
    let blocks = match parse_top_level_blocks(source) {
        Ok(blocks) => blocks,
        Err(error) if recover => match parse_top_level_blocks_for_tooling(source) {
            Ok(blocks) => {
                first_error = Some(error);
                blocks
            }
            Err(_) => return Err(error),
        },
        Err(error) => return Err(error),
    };

    let (imports, script) = if let Some(block) = blocks.iter().find(|block| block.name == "script")
    {
        let body = &source[block.content.start..block.content.end];
        let (mut imports, mut script) = match javascript_language(&block.attributes) {
            Some(lang) => (Vec::new(), crate::ScriptBlock {
                lang,
                source: body.to_owned(),
                span: block.content,
                line: 1,
                metadata: crate::ScriptMetadata {
                    state_vars: vec!["model".into()],
                    functions: vec!["dispatch".into()],
                    public_functions: vec!["dispatch".into()],
                    ..Default::default()
                },
            }),
            None => {
                let (imports, script, error) = script::parse_script_recovering(body);
                if let Some(error) = error {
                    let error = error.with_base(block.content.start);
                    if !recover {
                        return Err(error);
                    }
                    first_error.get_or_insert(error);
                }
                (imports, script)
            }
        };
        script.span = SourceSpan::new(block.content.start, block.content.end);
        script.line = crate::SourcePosition::at(source, block.content.start).line;
        for import in &mut imports {
            import.span = add_base(import.span, block.content.start);
            import.alias_span = add_base(import.alias_span, block.content.start);
            import.target_span = add_base(import.target_span, block.content.start);
        }
        (imports, Some(script))
    } else {
        (Vec::new(), None)
    };
    let imported_components: HashMap<String, ComponentImportTarget> = imports
        .iter()
        .map(|import| (import.alias.clone(), import.target.clone()))
        .collect();

    let template = match blocks.iter().find(|block| block.name == "template") {
        Some(block) => {
            let body = &source[block.content.start..block.content.end];
            match markup::parse_markup_at(body, block.content.start, &imported_components) {
                Ok(template) => Some(template),
                Err(error) if recover => {
                    first_error.get_or_insert(error);
                    markup::parse_markup_for_tooling_at(
                        body,
                        block.content.start,
                        &imported_components,
                    )
                    .ok()
                }
                Err(error) => return Err(error),
            }
        }
        None => None,
    };

    let style = blocks
        .iter()
        .find(|block| block.name == "style")
        .map(|block| {
            parse_style(
                &source[block.content.start..block.content.end],
                block.content.start,
            )
        })
        .transpose();
    let style = match style {
        Ok(style) => style,
        Err(error) if recover => {
            first_error.get_or_insert(error);
            None
        }
        Err(error) => return Err(error),
    };

    let props = blocks
        .iter()
        .find(|block| block.name == "props")
        .map(|block| {
            parse_props_at(
                &source[block.content.start..block.content.end],
                block.content.start,
            )
        })
        .transpose();
    let props = match props {
        Ok(props) => props,
        Err(error) if recover => {
            first_error.get_or_insert(error);
            None
        }
        Err(error) => return Err(error),
    };

    let (template_expressions, template_expression_positions) =
        match compile_template_expressions(source, template.as_ref()) {
            Ok(compiled) => compiled,
            Err(error) if recover => {
                first_error.get_or_insert(error);
                (Vec::new(), Vec::new())
            }
            Err(error) => return Err(error),
        };

    let component = ComponentFile {
        blocks,
        imports,
        props,
        template,
        script,
        style,
        template_expressions,
        template_expression_positions,
    };
    if validate_semantics
        && first_error.is_none()
        && let Err(error) = semantic::validate(source, &component)
    {
        if !recover {
            return Err(error);
        }
        first_error = Some(error);
    }
    Ok((component, first_error))
}

type CompiledTemplateExpressions = (
    Vec<crate::SharedCompiledExpression>,
    Vec<Option<crate::SourcePosition>>,
);

fn compile_template_expressions(
    source: &str,
    template: Option<&crate::TemplateBlock>,
) -> Result<CompiledTemplateExpressions, ParseError> {
    use crate::template::{AttributeValue, TemplateNode};

    struct Collected<'a> {
        source: &'a str,
        seen: HashSet<String>,
        expressions: Vec<crate::SharedCompiledExpression>,
        positions: Vec<Option<crate::SourcePosition>>,
    }

    impl Collected<'_> {
        fn push(&mut self, expression: crate::SharedCompiledExpression, span: SourceSpan) {
            self.expressions.push(expression);
            self.positions.push(
                (span != SourceSpan::default())
                    .then(|| crate::SourcePosition::at(self.source, span.start)),
            );
        }
    }

    fn compile(source: &str, span: SourceSpan, out: &mut Collected) -> Result<(), ParseError> {
        let normalized = source.trim();
        if !out.seen.insert(normalized.to_owned()) {
            return Ok(());
        }
        let expression =
            crate::compile_expression(source).map_err(|error| ParseError::InvalidTemplate {
                message: format!("invalid Luau expression: {error}"),
                span,
            })?;
        out.push(expression, span);
        Ok(())
    }

    fn attributes(
        attributes: &[crate::template::Attribute],
        out: &mut Collected,
    ) -> Result<(), ParseError> {
        for attribute in attributes {
            match &attribute.value {
                AttributeValue::Binding(expression) | AttributeValue::TwoWayBinding(expression) => {
                    compile(
                        expression,
                        attribute.span.unwrap_or_default(),
                        out,
                    )?;
                }
                AttributeValue::EventHandlerExpression { expression, .. } => {
                    if out.seen.insert(expression.source().to_owned()) {
                        out.push(expression.clone(), attribute.span.unwrap_or_default());
                    }
                }
                AttributeValue::EventHandlerCall { args, .. } => {
                    for expression in args {
                        compile(
                            expression,
                            attribute.span.unwrap_or_default(),
                            out,
                        )?;
                    }
                }
                AttributeValue::Static(_)
                | AttributeValue::InstanceBinding(_)
                | AttributeValue::EventHandler(_) => {}
            }
        }
        Ok(())
    }

    fn nodes(
        template_nodes: &[TemplateNode],
        out: &mut Collected,
    ) -> Result<(), ParseError> {
        for node in template_nodes {
            match node {
                TemplateNode::Element(element) => {
                    attributes(&element.attributes, out)?;
                    nodes(&element.children, out)?;
                }
                TemplateNode::Component(component) => {
                    attributes(&component.props, out)?;
                    nodes(&component.children, out)?;
                }
                TemplateNode::Expr(expression) => {
                    compile(
                        &expression.expression,
                        expression.expression_span,
                        out,
                    )?;
                }
                TemplateNode::If(condition) => {
                    compile(
                        &condition.condition,
                        condition.condition_span,
                        out,
                    )?;
                    nodes(&condition.then_children, out)?;
                    nodes(&condition.else_children, out)?;
                }
                TemplateNode::For(for_node) => {
                    compile(
                        &for_node.iterable,
                        for_node.iterable_span,
                        out,
                    )?;
                    if let Some(key) = &for_node.key {
                        compile(
                            key,
                            for_node.key_span.unwrap_or_default(),
                            out,
                        )?;
                    }
                    nodes(&for_node.children, out)?;
                }
                TemplateNode::Slot(slot) => nodes(&slot.children, out)?,
                TemplateNode::Text(_) => {}
            }
        }
        Ok(())
    }

    let mut out = Collected {
        source,
        seen: HashSet::new(),
        expressions: Vec::new(),
        positions: Vec::new(),
    };
    if let Some(template) = template {
        nodes(&template.root, &mut out)?;
    }
    Ok((out.expressions, out.positions))
}

/// Parse a static Luau table of typed prop declarations without executing code.
/// Returns declaration and value errors with byte spans relative to `source`.
pub fn parse_prop_declarations(source: &str) -> Result<crate::PropsBlock, ParseError> {
    props::parse_props_at(source, 0)
}

/// Conservative filter for graph diagnostics. A positive result still requires
/// a validated component and a resolved interface proxy.
pub fn may_have_interface_event_subscriptions(source: &str) -> bool {
    if !script::has_method_candidate(source) {
        return false;
    }
    let Ok(blocks) = parse_top_level_blocks(source) else {
        return false;
    };
    blocks.iter().any(|block| {
        block.name == "script"
            && javascript_language(&block.attributes).is_none()
            && script::has_event_method(&source[block.content.start..block.content.end])
    })
}

/// Parse a standalone Luau script block for editor tooling.
pub fn parse_luau_script(source: &str) -> Result<crate::ScriptBlock, ParseError> {
    parse_script(source).map(|(_, script)| script)
}

/// Parse the declaration list carried by an element's `style` attribute.
pub fn parse_inline_style(source: &str) -> Result<Vec<crate::style::Declaration>, ParseError> {
    styles::parse_inline_style(source)
}

const TOP_LEVEL_BLOCKS: &[&str] = &["props", "template", "script", "style", "i18n"];

/// Parse the complete top-level grammar while retaining ranges into `source`.
///
/// The block bodies are deliberately not copied or searched with a global
/// substring operation. The scanner advances from one validated block to the
/// next, so unknown content, duplicate blocks, attributes, ordering, and
/// source ranges cannot be silently discarded.
fn parse_top_level_blocks(source: &str) -> Result<Vec<ComponentBlock>, ParseError> {
    parse_top_level_blocks_impl(source, false)
}

fn parse_top_level_blocks_for_tooling(source: &str) -> Result<Vec<ComponentBlock>, ParseError> {
    parse_top_level_blocks_impl(source, true)
}

fn parse_top_level_blocks_impl(
    source: &str,
    recover_unclosed: bool,
) -> Result<Vec<ComponentBlock>, ParseError> {
    let mut blocks = Vec::new();
    let mut seen = HashSet::new();
    let mut offset = 0;

    while offset < source.len() {
        offset = skip_ascii_whitespace(source, offset);
        if offset == source.len() {
            break;
        }

        if source.as_bytes()[offset] != b'<' {
            if recover_unclosed {
                break;
            }
            return Err(ParseError::UnexpectedTopLevelContent {
                message: "expected a component block".into(),
                span: SourceSpan::new(offset, offset + 1),
            });
        }

        if source[offset..].starts_with("</") {
            if recover_unclosed {
                break;
            }
            let name = scan_tag_name(source, offset + 2).unwrap_or_default();
            return Err(ParseError::UnexpectedClose {
                tag: name,
                span: SourceSpan::new(
                    offset,
                    find_tag_end(source, offset + 2).map_or(offset + 2, |end| end + 1),
                ),
            });
        }

        let opening = match parse_opening_tag(source, offset) {
            Ok(opening) => opening,
            Err(_error) if recover_unclosed => break,
            Err(error) => return Err(error),
        };
        if !TOP_LEVEL_BLOCKS.contains(&opening.name.as_str()) {
            if recover_unclosed {
                break;
            }
            return Err(ParseError::UnknownBlock {
                name: opening.name,
                span: SourceSpan::new(offset, opening.end),
            });
        }

        if !seen.insert(opening.name.clone()) {
            if recover_unclosed {
                break;
            }
            return Err(ParseError::DuplicateBlock {
                name: opening.name,
                span: SourceSpan::new(offset, opening.end),
            });
        }

        if let Err(error) = validate_block_attributes(offset, &opening) {
            if recover_unclosed {
                break;
            }
            return Err(error);
        }

        let content_start = opening.end;
        let (content_end, close_end) = find_block_close(source, content_start, &opening.name, javascript_language(&opening.attributes).is_some());
        let Some((content_end, close_end)) = content_end.zip(close_end) else {
            if !recover_unclosed {
                return Err(ParseError::UnclosedBlock {
                    tag: opening.name,
                    span: SourceSpan::new(offset, opening.end),
                });
            }
            blocks.push(ComponentBlock {
                name: opening.name,
                attributes: opening.attributes,
                span: SourceSpan::new(offset, source.len()),
                open_tag: SourceSpan::new(offset, opening.end),
                content: SourceSpan::new(content_start, source.len()),
                close_tag: SourceSpan::new(source.len(), source.len()),
            });
            break;
        };

        if opening.name == "i18n" {
            if !recover_unclosed {
                return Err(ParseError::InvalidI18n {
                    message: format!(
                        "inline catalogs are not supported; declare files in mesh.contributes.i18n (line {})",
                        line_at(source, offset)
                    ),
                    span: SourceSpan::new(offset, close_end),
                });
            }
        }

        blocks.push(ComponentBlock {
            name: opening.name,
            attributes: opening.attributes,
            span: SourceSpan::new(offset, close_end),
            open_tag: SourceSpan::new(offset, opening.end),
            content: SourceSpan::new(content_start, content_end),
            close_tag: SourceSpan::new(content_end, close_end),
        });
        offset = close_end;
    }

    if !recover_unclosed && !seen.contains("template") {
        return Err(ParseError::MissingRequiredBlock {
            name: "template".into(),
            span: SourceSpan::new(source.len(), source.len()),
        });
    }

    Ok(blocks)
}

struct OpeningTag {
    name: String,
    attributes: Vec<BlockAttribute>,
    end: usize,
}

fn parse_opening_tag(source: &str, start: usize) -> Result<OpeningTag, ParseError> {
    let Some(end) = find_tag_end(source, start + 1) else {
        return Err(ParseError::MalformedTopLevelBlock {
            message: "opening tag has no closing `>`".into(),
            span: SourceSpan::new(start, source.len()),
        });
    };

    let name_start = start + 1;
    let Some(name_end) = scan_tag_name_end(source, name_start) else {
        return Err(ParseError::MalformedTopLevelBlock {
            message: "opening tag has no valid name".into(),
            span: SourceSpan::new(start, end + 1),
        });
    };
    let name = source[name_start..name_end].to_string();
    let mut cursor = name_end;
    let mut attributes = Vec::new();
    let mut attribute_names = HashSet::new();

    while cursor < end - 1 {
        cursor = skip_ascii_whitespace(source, cursor);
        if cursor >= end - 1 {
            break;
        }
        if source.as_bytes()[cursor] == b'/' {
            return Err(ParseError::InvalidBlockAttributes {
                name,
                message: "top-level blocks must use an explicit closing tag".into(),
                span: SourceSpan::new(cursor, end + 1),
            });
        }

        let attribute_start = cursor;
        let Some(attribute_end) = scan_attribute_name_end(source, cursor) else {
            return Err(ParseError::MalformedTopLevelBlock {
                message: "invalid attribute name".into(),
                span: SourceSpan::new(cursor, end + 1),
            });
        };
        let attribute_name = source[attribute_start..attribute_end].to_string();
        cursor = skip_ascii_whitespace(source, attribute_end);
        if source.as_bytes().get(cursor) != Some(&b'=') {
            return Err(ParseError::InvalidBlockAttributes {
                name,
                message: format!("attribute `{attribute_name}` must have a quoted value"),
                span: SourceSpan::new(attribute_start, attribute_end),
            });
        }
        cursor = skip_ascii_whitespace(source, cursor + 1);
        let Some(&quote) = source.as_bytes().get(cursor) else {
            return Err(ParseError::MalformedTopLevelBlock {
                message: "attribute value is missing".into(),
                span: SourceSpan::new(cursor, end + 1),
            });
        };
        if quote != b'"' && quote != b'\'' {
            return Err(ParseError::InvalidBlockAttributes {
                name,
                message: format!("attribute `{attribute_name}` must use single or double quotes"),
                span: SourceSpan::new(attribute_start, cursor + 1),
            });
        }
        let value_start = cursor + 1;
        let Some(relative_end) = source[value_start..].find(quote as char) else {
            return Err(ParseError::MalformedTopLevelBlock {
                message: format!("attribute `{attribute_name}` is unclosed"),
                span: SourceSpan::new(attribute_start, end + 1),
            });
        };
        let value_end = value_start + relative_end;
        cursor = value_end + 1;
        if !attribute_names.insert(attribute_name.clone()) {
            return Err(ParseError::InvalidBlockAttributes {
                name,
                message: format!("duplicate attribute `{attribute_name}`"),
                span: SourceSpan::new(attribute_start, cursor),
            });
        }
        attributes.push(BlockAttribute {
            name: attribute_name,
            value: source[value_start..value_end].to_string(),
            span: SourceSpan::new(attribute_start, cursor),
            value_span: SourceSpan::new(value_start, value_end),
        });
    }

    Ok(OpeningTag {
        name,
        attributes,
        end: end + 1,
    })
}

fn validate_block_attributes(start: usize, opening: &OpeningTag) -> Result<(), ParseError> {
    match opening.name.as_str() {
        "script" => {
            // Luau is the established default for an unadorned script block.
            // When `lang` is present, it is still validated explicitly so an
            // unsupported runtime language cannot be silently accepted.
            if opening.attributes.is_empty() {
                return Ok(());
            }
            let Some(attribute) = opening.attributes.first() else {
                return Err(ParseError::InvalidBlockAttributes {
                    name: opening.name.clone(),
                    message: "expected lang=\"luau\"".into(),
                    span: SourceSpan::new(start, opening.end),
                });
            };
            if opening.attributes.len() != 1 || attribute.name != "lang" {
                return Err(ParseError::InvalidBlockAttributes {
                    name: opening.name.clone(),
                    message: "only the lang attribute is supported".into(),
                    span: SourceSpan::new(start, opening.end),
                });
            }
            if attribute.value != "luau" && javascript_language(&opening.attributes).is_none() {
                return Err(ParseError::UnsupportedScriptLanguage {
                    language: attribute.value.clone(),
                    span: attribute.value_span,
                });
            }
        }
        "template" | "props" | "style" => {
            if !opening.attributes.is_empty() {
                return Err(ParseError::InvalidBlockAttributes {
                    name: opening.name.clone(),
                    message: "this block does not accept attributes".into(),
                    span: SourceSpan::new(start, opening.end),
                });
            }
        }
        "i18n" => {}
        _ => {}
    }
    Ok(())
}

fn javascript_language(attributes: &[BlockAttribute]) -> Option<crate::ScriptLang> {
    match attributes.first()?.value.as_str() {
        "js" | "javascript" => Some(crate::ScriptLang::JavaScript),
        "ts" | "typescript" => Some(crate::ScriptLang::TypeScript),
        _ => None,
    }
}

fn find_block_close(source: &str, start: usize, name: &str, javascript: bool) -> (Option<usize>, Option<usize>) {
    if name == "script" && javascript {
        for (offset, _) in source[start..].match_indices("</script") {
            let at = start + offset;
            if let Some((tag, end)) = parse_close_tag(source, at)
                && tag == name
            {
                return (Some(at), Some(end));
            }
        }
        return (None, None);
    }
    // `<props>` holds a Luau table, so both blocks follow Luau's comment and
    // string rules; `/* */` is a comment in `<style>` alone.
    let luau = matches!(name, "script" | "props");
    let mut cursor = start;
    let mut nested = 0usize;
    let mut quote = None;
    let mut line_comment = false;
    let mut block_comment = false;
    let mut long_delimiter = None;

    while cursor < source.len() {
        if let Some(delimiter) = long_delimiter {
            if let Some(end) = find_long_bracket_end(source, cursor, delimiter) {
                cursor = end;
                long_delimiter = None;
                continue;
            }
            return (None, None);
        }
        if line_comment {
            if source.as_bytes()[cursor] == b'\n' {
                line_comment = false;
            }
            cursor = advance_char(source, cursor);
            continue;
        }
        if block_comment {
            if source[cursor..].starts_with("*/") {
                block_comment = false;
                cursor += 2;
            } else {
                cursor = advance_char(source, cursor);
            }
            continue;
        }
        if let Some(active_quote) = quote {
            let byte = source.as_bytes()[cursor];
            if byte == b'\\' {
                cursor = skip_escaped_char(source, cursor);
            } else {
                if byte == active_quote {
                    quote = None;
                }
                cursor = advance_char(source, cursor);
            }
            continue;
        }

        if source[cursor..].starts_with("<!--") {
            if let Some(end) = source[cursor + 4..].find("-->") {
                cursor += 4 + end + 3;
                continue;
            }
            return (None, None);
        }
        if name == "style" && source[cursor..].starts_with("/*") {
            block_comment = true;
            cursor += 2;
            continue;
        }
        if luau && source[cursor..].starts_with("--") {
            if source[cursor..].starts_with("--[") {
                if let Some(delimiter) = long_bracket_delimiter(source, cursor + 2) {
                    long_delimiter = Some(delimiter);
                    cursor += 2 + delimiter.open_len;
                    continue;
                }
            }
            line_comment = true;
            cursor += 2;
            continue;
        }
        if luau
            && source.as_bytes()[cursor] == b'['
            && let Some(delimiter) = long_bracket_delimiter(source, cursor)
        {
            long_delimiter = Some(delimiter);
            cursor += delimiter.open_len;
            continue;
        }

        // In template text, quote characters are ordinary text. Only treat
        // them as protected delimiters while skipping an actual markup tag.
        // This keeps apostrophes in rendered text from changing the block
        // boundary while still protecting `</template>` in an attribute.
        if name == "template" {
            if source.as_bytes()[cursor] == b'<' {
                if source[cursor..].starts_with("</") {
                    if let Some((tag_name, tag_end)) = parse_close_tag(source, cursor)
                        && tag_name == name
                    {
                        if nested == 0 {
                            return (Some(cursor), Some(tag_end));
                        }
                        nested -= 1;
                        cursor = tag_end;
                    } else {
                        cursor = advance_char(source, cursor);
                    }
                } else if let Some((tag_name, tag_end, self_closing)) =
                    parse_inner_open_tag(source, cursor)
                {
                    if tag_name == name && !self_closing {
                        nested += 1;
                    }
                    cursor = tag_end;
                } else {
                    cursor = advance_char(source, cursor);
                }
            } else {
                cursor = advance_char(source, cursor);
            }
            continue;
        }

        match source.as_bytes()[cursor] {
            b'"' | b'\'' => {
                quote = Some(source.as_bytes()[cursor]);
                cursor = advance_char(source, cursor);
            }
            b'`' if luau => {
                quote = Some(b'`');
                cursor = advance_char(source, cursor);
            }
            b'<' if source[cursor..].starts_with("</") => {
                if let Some((tag_name, tag_end)) = parse_close_tag(source, cursor)
                    && tag_name == name
                {
                    if nested == 0 {
                        return (Some(cursor), Some(tag_end));
                    }
                    nested -= 1;
                    cursor = tag_end;
                } else {
                    cursor = advance_char(source, cursor);
                }
            }
            b'<' => {
                if let Some((tag_name, tag_end, self_closing)) =
                    parse_inner_open_tag(source, cursor)
                    && tag_name == name
                    && !self_closing
                {
                    nested += 1;
                    cursor = tag_end;
                } else {
                    cursor = advance_char(source, cursor);
                }
            }
            _ => cursor = advance_char(source, cursor),
        }
    }
    (None, None)
}

#[derive(Clone, Copy)]
struct LongBracketDelimiter {
    open_len: usize,
    close_len: usize,
}

fn long_bracket_delimiter(source: &str, start: usize) -> Option<LongBracketDelimiter> {
    let bytes = source.as_bytes();
    if bytes.get(start) != Some(&b'[') {
        return None;
    }
    let mut cursor = start + 1;
    while bytes.get(cursor) == Some(&b'=') {
        cursor += 1;
    }
    if bytes.get(cursor) != Some(&b'[') {
        return None;
    }
    let equals = cursor - start - 1;
    Some(LongBracketDelimiter {
        open_len: cursor + 1 - start,
        close_len: equals + 2,
    })
}

fn find_long_bracket_end(
    source: &str,
    start: usize,
    delimiter: LongBracketDelimiter,
) -> Option<usize> {
    let close = format!("]{}]", "=".repeat(delimiter.close_len.saturating_sub(2)));
    source[start..]
        .find(&close)
        .map(|offset| start + offset + close.len())
}

fn parse_close_tag(source: &str, start: usize) -> Option<(String, usize)> {
    let name_start = start + 2;
    let name_end = scan_tag_name_end(source, name_start)?;
    let name = source[name_start..name_end].to_string();
    let end = find_tag_end(source, name_end)?;
    if !source[name_end..end].trim().is_empty() {
        return None;
    }
    Some((name, end + 1))
}

fn parse_inner_open_tag(source: &str, start: usize) -> Option<(String, usize, bool)> {
    let name_start = start + 1;
    let name_end = scan_tag_name_end(source, name_start)?;
    let end = find_tag_end(source, name_end)?;
    let tail = source[name_end..end].trim();
    Some((
        source[name_start..name_end].to_string(),
        end + 1,
        tail.ends_with('/'),
    ))
}

pub(super) fn find_tag_end(source: &str, start: usize) -> Option<usize> {
    let mut cursor = start;
    let mut quote = None;
    while cursor < source.len() {
        let byte = source.as_bytes()[cursor];
        if let Some(active_quote) = quote {
            if byte == b'\\' {
                cursor = (cursor + 2).min(source.len());
                continue;
            }
            if byte == active_quote {
                quote = None;
            }
        } else if byte == b'"' || byte == b'\'' {
            quote = Some(byte);
        } else if byte == b'>' {
            return Some(cursor);
        }
        cursor += 1;
    }
    None
}

fn scan_tag_name(source: &str, start: usize) -> Option<String> {
    let end = scan_tag_name_end(source, start)?;
    Some(source[start..end].to_string())
}

fn scan_tag_name_end(source: &str, start: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let first = *bytes.get(start)?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    let mut end = start + 1;
    while let Some(byte) = bytes.get(end) {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b':') {
            end += 1;
        } else {
            break;
        }
    }
    Some(end)
}

fn scan_attribute_name_end(source: &str, start: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let first = *bytes.get(start)?;
    if !(first.is_ascii_alphabetic() || first == b'_' || first == b':') {
        return None;
    }
    let mut end = start + 1;
    while let Some(byte) = bytes.get(end) {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b':' | b'.') {
            end += 1;
        } else {
            break;
        }
    }
    Some(end)
}

fn skip_ascii_whitespace(source: &str, mut offset: usize) -> usize {
    while let Some(byte) = source.as_bytes().get(offset) {
        if !byte.is_ascii_whitespace() {
            break;
        }
        offset += 1;
    }
    offset
}

fn advance_char(source: &str, offset: usize) -> usize {
    source[offset..]
        .chars()
        .next()
        .map(|ch| offset + ch.len_utf8())
        .unwrap_or(offset)
}

fn skip_escaped_char(source: &str, offset: usize) -> usize {
    let after_escape = advance_char(source, offset);
    if after_escape < source.len() {
        advance_char(source, after_escape)
    } else {
        after_escape
    }
}

fn add_base(span: SourceSpan, base: usize) -> SourceSpan {
    SourceSpan::new(base + span.start, base + span.end)
}

fn line_at(source: &str, offset: usize) -> usize {
    source[..offset.min(source.len())]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count()
        + 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ComponentImportTarget, ScriptLang,
        style::{
            ContainerQuery, Selector, StyleValue, TransitionEasing,
            is_transition_safe_keyframe_property,
        },
        template::{AttributeValue, TemplateNode},
    };

    #[test]
    fn javascript_raw_text_accepts_quotes_in_regex_literals() {
        let source = r#"<template><text>{model}</text></template>
            <script lang="js">const model = /'/.test("don't");</script>"#;
        let component = parse_component(source).unwrap();
        assert_eq!(component.script.unwrap().lang, ScriptLang::JavaScript);
    }

    #[test]
    fn memoized_parses_match_a_fresh_parse_and_follow_source_edits() {
        let first = "<template><text>one</text></template>";
        let second = "<template><text>two</text></template>";
        let fresh = parse_component_impl(first, true, false).unwrap().0;
        for _ in 0..3 {
            let memoized = parse_component(first).unwrap();
            assert_eq!(format!("{memoized:?}"), format!("{fresh:?}"));
        }
        let edited = parse_component(second).unwrap();
        assert_ne!(format!("{edited:?}"), format!("{fresh:?}"));
        assert_eq!(
            format!("{:?}", parse_component(first).unwrap()),
            format!("{fresh:?}")
        );
    }

    #[test]
    fn memoization_never_retains_a_failed_parse() {
        let broken = "<template><text>unclosed</template>";
        assert!(parse_component(broken).is_err());
        assert!(parse_component(broken).is_err());
    }

    #[test]
    fn memoized_parses_share_one_allocation() {
        let memo = std::sync::Mutex::new(None);
        let source = "<template><text>shared</text></template>";
        let first = parse_component_memoized(&memo, source).unwrap();
        let second = parse_component_memoized(&memo, source).unwrap();
        assert!(std::sync::Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn the_parse_memo_stays_bounded() {
        let memo = std::sync::Mutex::new(None);
        let filler = "x".repeat(PARSE_MEMO_GENERATION_BYTES / 64);
        let sources: Vec<_> = (0..100)
            .map(|index| format!("<template><text>{index}{filler}</text></template>"))
            .collect();
        for source in &sources {
            parse_component_memoized(&memo, source).unwrap();
        }
        let parsed = parse_component_memoized(&memo, &sources[70]).unwrap();
        parse_component_memoized(&memo, &sources[0]).unwrap();
        assert!(
            std::sync::Arc::ptr_eq(
                &parsed,
                &parse_component_memoized(&memo, &sources[70]).unwrap()
            ),
            "recent sources stay"
        );
        let guard = memo.lock().unwrap();
        let memo = guard.as_ref().unwrap();
        for generation in [&memo.current, &memo.previous] {
            assert!(generation.bytes <= PARSE_MEMO_GENERATION_BYTES);
            assert!(generation.entry_count < sources.len());
        }
    }

    #[test]
    fn parse_minimal_component() {
        let source = r#"
<template>
  <text>Hello</text>
</template>
"#;
        let file = parse_component(source).unwrap();
        assert!(file.template.is_some());
        assert!(file.script.is_none());
        assert!(file.style.is_none());
        assert!(file.props.is_none());
    }

    #[test]
    fn component_ast_nodes_retain_absolute_source_spans() {
        let source = "\n<props>\n{width = { type = \"size\", default = \"10px\" }}\n</props>\n<template>\n  <box><text>Hello</text></box>\n</template>\n<script lang=\"luau\">\nlocal count = 1\n</script>\n<style>\nbox { opacity: 1; }\n</style>\n";
        let file = parse_component(source).expect("component parses");

        let props = file.props.as_ref().expect("props block");
        assert_eq!(
            &source[props.span.start..props.span.end],
            "\n{width = { type = \"size\", default = \"10px\" }}\n"
        );
        let prop = &props.props[0];
        assert_eq!(
            &source[prop.span.start..prop.span.end],
            "width = { type = \"size\", default = \"10px\" }"
        );

        let template = file.template.as_ref().expect("template block");
        let TemplateNode::Element(box_node) = &template.root[0] else {
            panic!("expected root element");
        };
        let box_start = source.find("<box>").expect("box opening");
        let box_end = source.find("</box>").expect("box closing") + "</box>".len();
        assert_eq!(box_node.span, SourceSpan::new(box_start, box_end));
        let TemplateNode::Element(text_node) = &box_node.children[0] else {
            panic!("expected nested text element");
        };
        let text_start = source.find("<text>").expect("text opening");
        let text_end = source.find("</text>").expect("text closing") + "</text>".len();
        assert_eq!(text_node.span, SourceSpan::new(text_start, text_end));
        let TemplateNode::Text(text) = &text_node.children[0] else {
            panic!("expected text node");
        };
        let hello_start = source.find("Hello").expect("text content");
        assert_eq!(text.span, SourceSpan::new(hello_start, hello_start + 5));

        let script = file.script.as_ref().expect("script block");
        let script_start = source.find("\nlocal count").expect("script body");
        let script_end = source.find("\n</script>").expect("script close") + 1;
        assert_eq!(script.span, SourceSpan::new(script_start, script_end));
        let style = file.style.as_ref().expect("style block");
        let style_start = source.find("\nbox { opacity").expect("style body");
        let style_end = source.find("\n</style>").expect("style close") + 1;
        assert_eq!(style.span, SourceSpan::new(style_start, style_end));
    }

    #[test]
    fn parse_errors_retain_a_typed_category_with_their_source_span() {
        let source = "<template><text /></template>\n<style>oops</style>";
        let error = parse_component(source).expect_err("invalid style should be rejected");

        assert_eq!(error.category(), ParseDiagnosticCategory::Style);
        assert!(error.span().start > source.find("<style>").unwrap());
        assert!(error.span().end > error.span().start);
    }

    #[test]
    fn parser_errors_retain_component_absolute_spans() {
        let source = "\n<template>\n{#if}\n</template>\n";
        let error = parse_component(source).expect_err("invalid condition accepted");
        let span = error.span();
        let directive = source.find("{#if}").expect("directive");
        assert_eq!(span, SourceSpan::new(directive, directive + 1));

        let source = "<script lang=\"luau\">value = 1</script>";
        let error = parse_component(source).expect_err("missing template accepted");
        assert_eq!(error.span(), SourceSpan::new(source.len(), source.len()));
    }

    #[test]
    fn preserves_top_level_block_order_and_source_spans() {
        let source = "  \n<template>\n  <box />\n</template>\n\n<script lang='luau'>\nvalue = 1\n</script>\n<style>\nbox { opacity: 1; }\n</style>\n";
        let file = parse_component(source).unwrap();

        let names: Vec<_> = file
            .blocks
            .iter()
            .map(|block| block.name.as_str())
            .collect();
        assert_eq!(names, ["template", "script", "style"]);

        let script = &file.blocks[1];
        assert_eq!(script.attributes[0].name, "lang");
        assert_eq!(script.attributes[0].value, "luau");
        assert_eq!(
            &source[script.attributes[0].value_span.start..script.attributes[0].value_span.end],
            "luau"
        );
        assert_eq!(
            &source[script.span.start..script.span.end],
            "<script lang='luau'>\nvalue = 1\n</script>"
        );
        assert_eq!(
            &source[script.content.start..script.content.end],
            "\nvalue = 1\n"
        );
        assert_eq!(
            &source[script.open_tag.start..script.open_tag.end],
            "<script lang='luau'>"
        );
        assert_eq!(
            &source[script.close_tag.start..script.close_tag.end],
            "</script>"
        );
    }

    #[test]
    fn rejects_invalid_top_level_block_grammar() {
        let cases = [
            (
                "<template><box /></template><unknown></unknown>",
                "unknown block <unknown>",
            ),
            (
                "<template><box /></template><template></template>",
                "duplicate block <template>",
            ),
            (
                "<style>box { opacity: 1; }</style>",
                "missing required block <template>",
            ),
            (
                "<template data='x'><box /></template>",
                "invalid attributes on <template>",
            ),
            (
                "<template><box /></template><script lang='lua'></script>",
                "unsupported script language `lua`",
            ),
        ];

        for (source, expected) in cases {
            let error = parse_component(source).expect_err("invalid top-level grammar");
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    #[test]
    fn block_closing_tags_inside_block_literals_are_not_boundaries() {
        let source = r#"
<template><text title="</template>">It's fine</text></template>
<script lang="luau">local marker = "</script>"</script>
<style>.literal::after { content: "</style>"; }</style>
"#;
        let file = parse_component(source).unwrap();

        assert_eq!(file.blocks.len(), 3);
        assert!(file.script.unwrap().source.contains("</script>"));
        assert_eq!(file.style.unwrap().rules.len(), 1);
    }

    #[test]
    fn rejects_stray_top_level_content_and_inline_i18n() {
        let error = parse_component("text\n<template><box /></template>").unwrap_err();
        assert!(error.to_string().contains("unexpected top-level content"));

        let error =
            parse_component("<template><box /></template>\n<i18n>{\"hello\": \"Hello\"}</i18n>")
                .unwrap_err();
        assert!(matches!(error, ParseError::InvalidI18n { .. }));
        assert!(error.to_string().contains("mesh.contributes.i18n"));
    }

    #[test]
    fn parse_props_block_through_component() {
        use crate::{PropType, PropValue};
        let source = r#"
<props>
{
    track_width = { type = "size", default = "20px", label = t("var.track_width") },
    anim_ms = { type = "duration", default = 120, min = 0, max = 600 },
}
</props>

<template>
  <slider class="audio-slider"/>
</template>

<style>
.audio-slider { width: prop(track_width); }
</style>
"#;
        let file = parse_component(source).unwrap();
        let props = file.props.expect("props block parsed");
        assert_eq!(props.props.len(), 2);
        assert_eq!(props.props[0].name, "track_width");
        assert_eq!(props.props[0].ty, PropType::Size);
        assert_eq!(
            props.props[0].default,
            Some(PropValue::String("20px".into()))
        );
        assert_eq!(props.props[1].ty, PropType::Duration);
        assert_eq!(props.props[1].max, Some(600.0));
    }

    #[test]
    fn rejects_inline_i18n_with_a_migration_message_and_source_line() {
        let source = "\n<template><text>Hello</text></template>\n\n<i18n>\n{}\n</i18n>\n";
        let error = parse_component(source).expect_err("inline catalogs must be rejected");
        assert!(matches!(error, ParseError::InvalidI18n { .. }));
        let message = error.to_string();
        assert!(
            message.contains("line 4"),
            "unexpected source location: {message}"
        );
        assert!(message.contains("mesh.contributes.i18n"));
    }

    #[test]
    fn rejects_removed_html_compat_tags() {
        let source = r#"
<template>
  <div>Hello</div>
</template>
"#;
        let err = parse_component(source).unwrap_err();
        assert!(
            err.to_string().contains("unknown UI tag <div>"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn parse_full_component() {
        let source = r#"
<template>
  <box>
    <text class="title">{ title }</text>
    <button onclick="onTap">Click me</button>
  </box>
</template>

<script lang="luau">
local title = "Hello"
function onTap()
    title = "Clicked!"
end
</script>

<style>
.title {
    color: var(--color-on-surface);
    font-size: var(--typography-size-lg);
}

button {
    background: var(--color-primary);
    padding: 8px;
}
</style>
"#;
        let file = parse_component(source).unwrap();

        let tmpl = file.template.unwrap();
        assert_eq!(tmpl.root.len(), 1);

        let script = file.script.unwrap();
        assert_eq!(script.lang, ScriptLang::Luau);
        assert!(script.source.contains("function onTap"));

        let style = file.style.unwrap();
        assert_eq!(style.rules.len(), 2);
        match &style.rules[0].declarations[0].value {
            StyleValue::Var(name) => assert_eq!(name, "--color-on-surface"),
            other => panic!("expected var, got {other:?}"),
        }
    }

    #[test]
    fn parse_expression_interpolation() {
        let source = r#"
<template>
  <text>Time: { formatTime(time) }</text>
</template>
"#;
        let file = parse_component(source).unwrap();
        let tmpl = file.template.unwrap();
        match &tmpl.root[0] {
            TemplateNode::Element(el) => {
                assert_eq!(el.tag, "text");
                assert!(!el.children.is_empty());
            }
            _ => panic!("expected element"),
        }
    }

    #[test]
    fn script_line_and_template_expression_positions_point_into_the_file() {
        let file = parse_component(
            "<template>\n  <text>{label}</text>\n  <button disabled={busy}>Go</button>\n</template>\n<script>\nlabel = \"\"\nbusy = false\n</script>\n",
        )
        .unwrap();

        // The body starts right after `<script>`, on its line.
        assert_eq!(file.script.as_ref().unwrap().line, 5);
        let sources: Vec<_> = file
            .template_expressions
            .iter()
            .map(|expression| expression.source().trim().to_owned())
            .collect();
        assert_eq!(sources, ["label", "busy"]);
        assert_eq!(
            file.template_expression_positions,
            [
                Some(crate::SourcePosition { line: 2, column: 10 }),
                Some(crate::SourcePosition { line: 3, column: 20 }),
            ]
        );
    }

    #[test]
    fn template_expressions_are_deduplicated_compiled_artifacts() {
        let file = parse_component(
            r#"
<template>
  <text>{count > 0}</text>
  <text>{ count > 0 }</text>
</template>
"#,
        )
        .unwrap();

        assert_eq!(file.template_expressions.len(), 1);
        let cached = crate::compile_expression("count > 0").unwrap();
        assert!(std::sync::Arc::ptr_eq(
            &file.template_expressions[0],
            &cached
        ));
    }

    #[test]
    fn rejects_malformed_interpolation_with_source_location() {
        for (body, expected) in [
            ("{name", "unterminated interpolation"),
            ("{}", "empty interpolation"),
            ("{name + }", "malformed Luau interpolation"),
        ] {
            let source = format!("<template>\n  <text>{body}</text>\n</template>");
            let error = parse_component(&source).expect_err("malformed interpolation accepted");
            let message = error.to_string();
            assert!(message.contains(expected), "{message}");
            assert!(message.contains("line 2"), "{message}");
            assert!(message.contains("column "), "{message}");
        }
    }

    #[test]
    fn interpolation_spans_cover_braces_and_expression_body() {
        let source = "<template>\n  <text>{t(\"}\")}</text>\n</template>";
        let file = parse_component(source).expect("quoted brace expression parses");
        let TemplateNode::Element(text) = &file.template.unwrap().root[0] else {
            panic!("expected text element");
        };
        let [TemplateNode::Expr(expression)] = text.children.as_slice() else {
            panic!("expected one interpolation");
        };
        let start = source.find('{').expect("opening brace");
        let end = source.find("}</text>").expect("closing brace") + 1;
        assert_eq!(expression.span, SourceSpan::new(start, end));
        assert_eq!(
            &source[expression.expression_span.start..expression.expression_span.end],
            r#"t("}")"#
        );
    }

    #[test]
    fn control_flow_is_lexed_and_spanned_before_markup_lowering() {
        let source = r#"<template>
{#if show}
  {#for item in items key={item.id}}<text>{item.name}</text>{/for}
{:else if fallback}
  <text>fallback</text>
{:else}
  <text>hidden</text>
{/if}
</template>"#;
        let file = parse_component(source).expect("control-flow parses");
        let TemplateNode::If(if_node) = &file.template.unwrap().root[0] else {
            panic!("expected if node");
        };
        let if_start = source.find("{#if").expect("if opening");
        let if_end = source.find("{/if}").expect("if closing") + "{/if}".len();
        assert_eq!(if_node.span, SourceSpan::new(if_start, if_end));
        assert_eq!(
            &source[if_node.condition_span.start..if_node.condition_span.end],
            "show"
        );
        let TemplateNode::For(for_node) = &if_node.then_children[0] else {
            panic!("expected for node");
        };
        let for_start = source.find("{#for").expect("for opening");
        let for_end = source.find("{/for}").expect("for closing") + "{/for}".len();
        assert_eq!(for_node.span, SourceSpan::new(for_start, for_end));
        assert_eq!(
            &source[for_node.iterable_span.start..for_node.iterable_span.end],
            "items"
        );
        let key_span = for_node.key_span.expect("key span");
        assert_eq!(&source[key_span.start..key_span.end], "item.id");
    }

    #[test]
    fn rejects_mismatched_control_flow_braces() {
        for body in ["{/if}", "{#if show}{/for}", "{#if show}{:else}{:else}{/if}"] {
            let source = format!("<template>{body}</template>");
            let error = parse_component(&source).expect_err("malformed control flow accepted");
            assert!(
                error.to_string().contains("directive")
                    || error.to_string().contains("unexpected")
                    || error.to_string().contains("closes"),
                "{error}"
            );
        }
    }

    #[test]
    fn attribute_interpolations_retain_their_brace_span() {
        let source =
            r#"<template><button title={tooltip} onclick="{activate}">Open</button></template>"#;
        let file = parse_component(source).expect("attribute interpolations parse");
        let TemplateNode::Element(button) = &file.template.unwrap().root[0] else {
            panic!("expected button");
        };
        let title = &button.attributes[0];
        let title_start = source.find("{tooltip}").expect("title expression");
        assert_eq!(
            title.span,
            Some(SourceSpan::new(title_start, title_start + 9))
        );
        let onclick = &button.attributes[1];
        let onclick_start = source.find("{activate}").expect("handler expression");
        assert_eq!(
            onclick.span,
            Some(SourceSpan::new(onclick_start, onclick_start + 10))
        );
    }

    #[test]
    fn classifies_standalone_prop_reference() {
        let source = r#"
<props>
{
    track_width = { type = "size", default = "20px" },
    gap = { type = "size", default = "4px" },
}
</props>
<template><box /></template>
<style>
.mixer {
    width: prop(track_width);
    height: var(--track-height);
    padding: calc(prop(gap) * 2);
}
</style>
"#;
        let file = parse_component(source).unwrap();
        let decls = &file.style.unwrap().rules[0].declarations;
        // Standalone prop(name) -> StyleValue::Prop.
        assert!(matches!(&decls[0].value, StyleValue::Prop(name) if name == "track_width"));
        // var() unaffected.
        assert!(matches!(&decls[1].value, StyleValue::Var(name) if name == "--track-height"));
        // prop() embedded in calc() stays Literal for later substitution.
        assert!(
            matches!(&decls[2].value, StyleValue::Literal(value) if value.contains("prop(gap)"))
        );
    }

    #[test]
    fn prop_diagnostic_spans_the_offending_occurrence_and_checks_inline_styles() {
        for suffix in [
            "<template><box /></template><style>.a { color: prop(accent); } .b { width: prop( accent ); }</style>",
            "<template><box style=\"color: prop(accent); width: prop( accent );\" /></template>",
        ] {
            let source = format!(
                r##"<props>{{ accent = {{ type = "color", default = "#fff" }} }}</props>{suffix}"##
            );
            let ParseError::InvalidSemantics { span, message } =
                parse_component(&source).unwrap_err()
            else {
                panic!("expected a CSS type diagnostic");
            };
            assert!(message.contains("requires a length"));
            assert_eq!(&source[span.start..span.end], "prop( accent )");
        }
        let source = r#"<template><box style="width: prop(missing);" /></template>"#;
        let ParseError::InvalidSemantics { span, .. } = parse_component(source).unwrap_err() else {
            panic!("expected unknown inline prop");
        };
        assert_eq!(&source[span.start..span.end], "prop(missing)");
    }

    #[test]
    fn inline_prop_spans_skip_other_attributes_and_preserve_xml_entities() {
        for source in [
            r#"<template><box title="width: prop(missing);" style="width: prop(missing);" /></template>"#,
            r#"<template><box title={"quoted"} style="width: prop(&#109;issing);" /></template>"#,
            r#"<template><box style="width: prop(missing);" style:opacity={fade} /></template>"#,
        ] {
            let ParseError::InvalidSemantics { span, .. } = parse_component(source).unwrap_err()
            else {
                panic!("expected inline prop diagnostic");
            };
            let start = source.rfind("prop(").unwrap();
            let end = source[start..].find(')').unwrap() + start + 1;
            assert_eq!(span, SourceSpan::new(start, end));
        }
    }

    #[test]
    fn rejects_undefined_and_empty_style_props() {
        for style in [
            ".root { width: prop(missing); }",
            ".root { width: prop(); }",
        ] {
            let source = format!("<template><box /></template><style>{style}</style>");
            let error = parse_component(&source).expect_err("invalid style prop accepted");
            assert!(matches!(error, ParseError::InvalidSemantics { .. }));
            assert!(error.to_string().contains("prop"));
        }
    }

    #[test]
    fn rejects_prop_type_when_css_domain_does_not_match() {
        let source = r##"
<props>
{
    accent = { type = "color", default = "#fff" },
}
</props>
<template><box /></template>
<style>
.root { width: prop(accent); }
</style>
"##;
        let error = parse_component(source).expect_err("wrong CSS prop domain accepted");
        assert!(matches!(error, ParseError::InvalidSemantics { .. }));
        assert!(error.to_string().contains("requires a length value"));
    }

    #[test]
    fn accepts_embedded_props_that_match_css_domains() {
        let source = r#"
<props>
{
    gap = { type = "size", default = "4px" },
    anim_ms = { type = "duration", default = 120 },
}
</props>
<template><box /></template>
<style>
.root {
  width: calc(prop(gap) * 2);
  transition-duration: prop(anim_ms);
  content: "prop(not_a_component_prop)";
}
</style>
"#;
        parse_component(source).expect("matching CSS prop domains rejected");
    }

    #[test]
    fn rejects_prop_reference_in_keyframes() {
        let source = r#"
<template><box /></template>
<style>
@keyframes grow {
    0% { width: prop(track_width); }
    100% { opacity: 1; }
}
</style>
"#;
        let err = parse_component(source).unwrap_err().to_string();
        assert!(err.contains("cannot use var() references"), "{err}");
    }

    #[test]
    fn parse_style_tokens_and_literals() {
        let source = r#"
<template><box /></template>
<style>
box {
    gap: 8px;
    padding: var(--spacing-md);
    background: var(--bg);
    border-radius: var(--radius-lg) 0 0 var(--radius-lg);
    color: var(--fg, var(--bg));
}
</style>
"#;
        let file = parse_component(source).unwrap();
        let style = file.style.unwrap();
        let decls = &style.rules[0].declarations;
        assert!(matches!(&decls[0].value, StyleValue::Literal(v) if v == "8px"));
        assert!(matches!(&decls[1].value, StyleValue::Var(v) if v == "--spacing-md"));
        assert!(matches!(&decls[2].value, StyleValue::Var(v) if v == "--bg"));
        assert!(matches!(
            &decls[3].value,
            StyleValue::Literal(v) if v == "var(--radius-lg) 0 0 var(--radius-lg)"
        ));
        assert!(matches!(&decls[4].value, StyleValue::Var(v) if v == "--fg, var(--bg)"));
        assert!(style.rules[0].container_query.is_none());
        assert!(style.keyframes.is_empty());
    }

    #[test]
    fn parse_grouped_selectors_into_multiple_rules() {
        let source = r#"
<template><box /></template>
<style>
.panel, #main {
    color: #fff;
}
</style>
"#;
        let file = parse_component(source).unwrap();
        let style = file.style.unwrap();
        assert_eq!(style.rules.len(), 2);
        assert!(matches!(&style.rules[0].selector, Selector::Class(name) if name == "panel"));
        assert!(matches!(&style.rules[1].selector, Selector::Id(name) if name == "main"));
    }

    #[test]
    fn parse_container_query_rules() {
        let source = r#"
<template><box /></template>
<style>
@container (max-width: 640px) {
    .sidebar {
        width: 100%;
        overflow-y: auto;
    }
}
</style>
"#;
        let file = parse_component(source).unwrap();
        let style = file.style.unwrap();
        assert_eq!(style.rules.len(), 1);
        let rule = &style.rules[0];
        assert_eq!(
            rule.container_query,
            Some(ContainerQuery {
                max_width: Some(640.0),
                ..Default::default()
            })
        );
        assert!(matches!(&rule.selector, Selector::Class(name) if name == "sidebar"));
    }

    #[test]
    fn unsupported_media_rule_reports_at_rule_name() {
        let source = r#"
<template><box /></template>
<style>
@media (min-width: 640px) {
    .panel {
        color: #fff;
    }
}
</style>
"#;
        let err = parse_component(source).unwrap_err().to_string();
        assert!(err.contains("unsupported at-rule '@media'"), "{err}");
    }

    #[test]
    fn keyframe_property_helper_accepts_transition_safe_properties() {
        for property in [
            "opacity",
            "transform",
            "background-color",
            "border-color",
            "border-radius",
            "padding",
            "font-size",
            "inset",
            "filter",
            "backdrop-filter",
            "box-shadow",
        ] {
            assert!(is_transition_safe_keyframe_property(property), "{property}");
        }
    }

    #[test]
    fn keyframe_property_helper_rejects_unsupported_properties() {
        for property in [
            "grid-template-columns",
            "display",
            "position",
            "container-type",
        ] {
            assert!(
                !is_transition_safe_keyframe_property(property),
                "{property}"
            );
        }
    }

    #[test]
    fn parse_percentage_keyframes() {
        let source = r#"
<template><box /></template>
<style>
@keyframes pulse {
    0% { opacity: 0; }
    50% { opacity: 0.5; }
    100% { opacity: 1; }
}
</style>
"#;
        let file = parse_component(source).unwrap();
        let style = file.style.unwrap();
        assert_eq!(style.keyframes.len(), 1);
        assert_eq!(style.keyframes[0].name, "pulse");
        assert_eq!(style.keyframes[0].stops.len(), 3);
        assert_eq!(style.keyframes[0].stops[0].offset, 0.0);
        assert_eq!(style.keyframes[0].stops[1].offset, 0.5);
        assert_eq!(style.keyframes[0].stops[2].offset, 1.0);
    }

    #[test]
    fn parse_validated_per_keyframe_easing() {
        let source = r#"
<template><box /></template>
<style>
@keyframes pulse {
    0% { opacity: 0; animation-timing-function: ease-in; }
    50% { opacity: 0.5; animation-timing-function: steps(4, jump-start); }
    100% { opacity: 1; }
}
</style>
"#;
        let file = parse_component(source).expect("per-keyframe easing parses");
        let stops = &file.style.expect("style").keyframes[0].stops;

        assert_eq!(stops[0].easing, Some(TransitionEasing::EaseIn));
        assert_eq!(
            stops[1].easing,
            Some(TransitionEasing::Steps(
                4,
                crate::style::StepPosition::JumpStart
            ))
        );
        assert_eq!(stops[2].easing, None);
        assert!(
            stops[0]
                .declarations
                .iter()
                .all(|declaration| declaration.property != "animation-timing-function")
        );
    }

    #[test]
    fn parse_from_keyframe_alias_as_zero_percent() {
        let source = r#"
<template><box /></template>
<style>
@keyframes pulse {
    from { opacity: 0; }
    100% { opacity: 1; }
}
</style>
"#;
        let file = parse_component(source).expect("from alias is equivalent to 0%");
        let stops = &file.style.expect("style").keyframes[0].stops;
        assert_eq!(stops[0].offset, 0.0);
        assert_eq!(stops[1].offset, 1.0);
    }

    #[test]
    fn parse_to_keyframe_alias_as_one_hundred_percent() {
        let source = r#"
<template><box /></template>
<style>
@keyframes pulse {
    0% { opacity: 0; }
    to { opacity: 1; }
}
</style>
"#;
        let file = parse_component(source).expect("to alias is equivalent to 100%");
        let stops = &file.style.expect("style").keyframes[0].stops;
        assert_eq!(stops[0].offset, 0.0);
        assert_eq!(stops[1].offset, 1.0);
    }

    #[test]
    fn parse_filter_and_shadow_keyframes() {
        let source = r#"
<template><box /></template>
<style>
@keyframes pulse {
    0% { filter: blur(4px); }
    50% { box-shadow: 0 2px 8px #00000080; }
    75% { backdrop-filter: blur(2px); }
    100% { opacity: 1; }
}
</style>
"#;
        let file = parse_component(source).unwrap();
        let style = file.style.unwrap();
        let properties: Vec<_> = style.keyframes[0]
            .stops
            .iter()
            .flat_map(|stop| stop.declarations.iter())
            .map(|declaration| declaration.property.as_str())
            .collect();

        assert!(properties.contains(&"filter"));
        assert!(properties.contains(&"box-shadow"));
        assert!(properties.contains(&"backdrop-filter"));
        assert!(properties.contains(&"opacity"));
    }

    #[test]
    fn reject_unsupported_keyframe_property() {
        let source = r#"
<template><box /></template>
<style>
@keyframes pulse {
    0% { grid-template-columns: 1fr 1fr; }
    100% { opacity: 1; }
}
</style>
"#;
        let err = parse_component(source).unwrap_err().to_string();
        assert!(
            err.contains("unsupported keyframe property 'grid-template-columns'"),
            "{err}"
        );
    }

    #[test]
    fn reject_non_runnable_keyframes() {
        let source = r#"
<template><box /></template>
<style>
@keyframes pulse {
    0% { }
    100% { }
}
</style>
"#;
        let err = parse_component(source).unwrap_err().to_string();
        assert!(
            err.contains("keyframes 'pulse' has no supported animatable properties"),
            "{err}"
        );
    }

    #[test]
    fn parse_self_closing_element() {
        let source = r#"
<template>
  <icon name="battery" size="24"/>
</template>
"#;
        let file = parse_component(source).unwrap();
        let tmpl = file.template.unwrap();
        match &tmpl.root[0] {
            TemplateNode::Element(el) => {
                assert_eq!(el.tag, "icon");
                assert_eq!(el.children.len(), 0);
                assert_eq!(el.attributes.len(), 2);
            }
            _ => panic!("expected self-closing element"),
        }
    }

    #[test]
    fn parse_binding_and_event_attributes() {
        let source = r#"
<template>
  <input value="{volume}" onchange="onVolumeChange"/>
</template>
"#;
        let file = parse_component(source).unwrap();
        let tmpl = file.template.unwrap();
        match &tmpl.root[0] {
            TemplateNode::Element(el) => {
                assert!(
                    matches!(&el.attributes[0].value, AttributeValue::Binding(v) if v == "volume")
                );
                assert!(
                    matches!(&el.attributes[1].value, AttributeValue::EventHandlerExpression { source, .. } if source == "onVolumeChange")
                );
            }
            _ => panic!("expected element"),
        }
    }

    #[test]
    fn parse_unquoted_brace_event_attribute() {
        let source = r#"
<template>
  <button onclick={onTap}>Click</button>
</template>
"#;
        let file = parse_component(source).unwrap();
        let tmpl = file.template.unwrap();
        match &tmpl.root[0] {
            TemplateNode::Element(el) => {
                assert!(
                    matches!(&el.attributes[0].value, AttributeValue::EventHandlerExpression { source, .. } if source == "onTap")
                );
            }
            _ => panic!("expected element"),
        }
    }

    #[test]
    fn script_source_passed_through_unchanged() {
        let source = r#"
<template>
  <text>{title}</text>
</template>

<script lang="luau">
mesh.state.set("title", "Hello")
mesh.state.set("count", 0)

function onTap()
    local tmp = count + 1
    count = tmp
end
</script>
"#;
        let file = parse_component(source).unwrap();
        let script = file.script.unwrap();
        assert!(
            script
                .source
                .contains("mesh.state.set(\"title\", \"Hello\")")
        );
        assert!(script.source.contains("local tmp = count + 1"));
    }

    #[test]
    fn local_declarations_preserved_verbatim() {
        let source = r#"
<template><box /></template>
<script lang="luau">
local handler = function() end
local audio = require("mesh.audio")
mesh.service.bind("audio.muted", "audio_muted")
mesh.service.on("audio", "sync_audio_state")
</script>
"#;
        let file = parse_component(source).unwrap();
        let script = file.script.unwrap();
        assert!(script.source.contains("local handler = function()"));
        assert!(
            script
                .source
                .contains("local audio = require(\"mesh.audio\")")
        );
        assert!(
            script
                .source
                .contains("mesh.service.bind(\"audio.muted\", \"audio_muted\")")
        );
        assert!(
            script
                .source
                .contains("mesh.service.on(\"audio\", \"sync_audio_state\")")
        );
    }

    #[test]
    fn parse_two_way_binding() {
        let source = r#"
<template>
  <input type="text" bind:value="searchQuery"/>
</template>
"#;
        let file = parse_component(source).unwrap();
        let tmpl = file.template.unwrap();
        match &tmpl.root[0] {
            TemplateNode::Element(el) => {
                assert!(matches!(&el.attributes[0].value, AttributeValue::Static(_)));
                assert!(
                    matches!(&el.attributes[1].value, AttributeValue::TwoWayBinding(v) if v == "searchQuery")
                );
            }
            _ => panic!("expected element"),
        }
    }

    #[test]
    fn parse_semantic_input_tags() {
        let source = r#"
<template>
  <panel>
    <text-input value="{name}"/>
    <password-input value="{secret}"/>
    <search-input value="{query}"/>
    <number-input value="{count}"/>
    <email-input value="{email}"/>
    <url-input value="{website}"/>
  </panel>
</template>
"#;
        let file = parse_component(source).unwrap();
        let tmpl = file.template.unwrap();
        let TemplateNode::Element(root) = &tmpl.root[0] else {
            panic!("expected root element");
        };
        let tags: Vec<_> = root
            .children
            .iter()
            .map(|child| match child {
                TemplateNode::Element(el) => el.tag.as_str(),
                _ => panic!("expected input element"),
            })
            .collect();
        assert_eq!(
            tags,
            [
                "text-input",
                "password-input",
                "search-input",
                "number-input",
                "email-input",
                "url-input",
            ]
        );
    }

    #[test]
    fn rejects_uppercase_builtin_tags() {
        let source = r#"
<template>
  <Text>Not a builtin primitive</Text>
</template>
"#;
        let err = parse_component(source).unwrap_err();
        assert!(
            err.to_string()
                .contains("built-in UI tag <Text> must be lowercase; use <text> instead"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn parses_pascal_case_custom_components() {
        let source = r#"
<template>
  <BatteryWidget percent="{percent}"/>
</template>
<script lang="luau">
local BatteryWidget = require("./components/battery-widget.mesh")
</script>
"#;
        let file = parse_component(source).unwrap();
        assert_eq!(file.imports.len(), 1);
        let tmpl = file.template.unwrap();
        match &tmpl.root[0] {
            TemplateNode::Component(component) => assert_eq!(component.name, "BatteryWidget"),
            other => panic!("expected component ref, got {other:?}"),
        }
    }

    #[test]
    fn lowercase_module_requires_are_library_loads() {
        let component = parse_component(
            r#"<script lang="luau">
local lib = require("@test/lib")
local Card = require("@test/card")
</script>
<template><Card /></template>"#,
        )
        .unwrap();
        let aliases: Vec<_> = component
            .imports
            .iter()
            .map(|import| import.alias.as_str())
            .collect();
        assert_eq!(aliases, ["Card"]);
    }

    #[test]
    fn import_targets_use_the_decoded_luau_string() {
        let source = r#"
<template>
  <BatteryWidget />
  <VolumeBar />
  <Clock />
</template>
<script lang="luau">
local BatteryWidget = require("./components/battery\u{2d}widget.mesh")
local VolumeBar = require('@mesh\x2fvolume-bar')
local Clock = require([[
./clock.mesh]])
</script>
"#;
        let file = parse_component(source).unwrap();
        let targets = file
            .imports
            .iter()
            .map(|import| (import.alias.as_str(), import.target.clone()))
            .collect::<Vec<_>>();
        assert_eq!(
            targets,
            vec![
                (
                    "BatteryWidget",
                    ComponentImportTarget::ComponentLocal("./components/battery-widget.mesh".into())
                ),
                (
                    "VolumeBar",
                    ComponentImportTarget::ComponentModule("@mesh/volume-bar".into())
                ),
                (
                    "Clock",
                    ComponentImportTarget::ComponentLocal("./clock.mesh".into())
                ),
            ]
        );
    }

    #[test]
    fn rejects_unimported_pascal_case_custom_components() {
        let source = r#"
<template>
  <BatteryWidget percent="{percent}"/>
</template>
"#;
        let err = parse_component(source).unwrap_err();
        assert!(
            err.to_string()
                .contains("component <BatteryWidget> is not imported"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn preserves_require_import_spans_and_source() {
        let source = r#"
<template>
  <BatteryWidget />
  <VolumeBar />
</template>
<script lang="luau">
local BatteryWidget = require("./components/battery-widget.mesh")
local VolumeBar = require("@mesh/volume-bar")
local audio = require("mesh.audio@>=1.0")
mesh.state.set("ready", true)
</script>
"#;
        let file = parse_component(source).unwrap();
        assert_eq!(file.imports.len(), 3);
        assert!(matches!(
            file.imports[0].target,
            ComponentImportTarget::ComponentLocal(_)
        ));
        assert!(matches!(
            file.imports[1].target,
            ComponentImportTarget::ComponentModule(_)
        ));
        assert!(matches!(
            file.imports[2].target,
            ComponentImportTarget::InterfaceApi { .. }
        ));
        let first_import = &file.imports[0];
        let first_start = source
            .find("local BatteryWidget = require")
            .expect("first import");
        let first_end = source[first_start..]
            .find('\n')
            .map(|offset| first_start + offset)
            .expect("import line end");
        assert_eq!(
            &source[first_import.span.start..first_import.span.end],
            &source[first_start..first_end]
        );
        assert_eq!(
            &source[first_import.alias_span.start..first_import.alias_span.end],
            "BatteryWidget"
        );
        let script = file.script.unwrap();
        assert!(script.source.contains("local BatteryWidget = require"));
        assert_eq!(script.source.lines().count(), 5);
        assert_eq!(&source[script.span.start..script.span.end], script.source);
    }

    #[test]
    fn parses_luau_require_imports_without_stripping_source() {
        let source = r#"
<template>
  <BatteryWidget />
  <VolumeBar />
</template>
<script lang="luau">
local BatteryWidget = require("./components/battery-widget.mesh")
local VolumeBar = require("@mesh/volume-bar")
local audio = require("mesh.audio@>=1.0")
</script>
"#;
        let file = parse_component(source).unwrap();
        assert_eq!(file.imports.len(), 3);
        assert!(matches!(
            file.imports[0].target,
            ComponentImportTarget::ComponentLocal(_)
        ));
        assert!(matches!(
            file.imports[1].target,
            ComponentImportTarget::ComponentModule(_)
        ));
        assert!(matches!(
            file.imports[2].target,
            ComponentImportTarget::InterfaceApi { .. }
        ));
        let script = file.script.unwrap();
        assert!(
            script
                .source
                .contains("local BatteryWidget = require(\"./components/battery-widget.mesh\")")
        );
    }

    #[test]
    fn legacy_import_syntax_is_preserved_without_registering_an_import() {
        let source = r#"<template><box /></template>
<script lang="luau">
import Legacy from "./legacy.mesh"
</script>"#;
        let component = parse_component(source).unwrap();
        assert!(component.imports.is_empty());
        let script = component.script.unwrap();
        assert_eq!(&source[script.span.start..script.span.end], script.source);
        assert!(script.source.contains("import Legacy from"));
    }

    #[test]
    fn legacy_import_does_not_authorize_a_component_tag() {
        let source = r#"<template><Legacy /></template>
<script lang="luau">
import Legacy from "./legacy.mesh"
</script>"#;
        let error = parse_component(source).unwrap_err();
        assert!(error.to_string().contains("local Legacy = require"));
    }

    #[test]
    fn derives_script_metadata_from_luau_ast() {
        let source = r#"
<template><box /></template>
<script lang="luau">
-- function Fake() end
local docs = [=[import Fake from "./fake.mesh" mesh.state.set("fake", true) function Fake() end]=]
local BatteryWidget = require(
  "./battery.mesh"
)
local audio = require(
  "mesh.audio@>=1.0"
)
mesh.state.set(
  "ready",
  true
)
mesh.service.bind(
  "battery.level",
  "battery_level"
)
function
  refresh()
end
</script>
"#;

        let file = parse_component(source).unwrap();
        assert_eq!(file.imports.len(), 2);
        let script = file.script.unwrap();
        assert!(script.metadata.state_vars.contains(&"ready".to_string()));
        assert!(!script.metadata.state_vars.contains(&"fake".to_string()));
        assert!(script.metadata.functions.contains(&"refresh".to_string()));
        assert!(!script.metadata.functions.contains(&"Fake".to_string()));
        assert_eq!(
            script.metadata.service_bindings,
            vec![("battery.level".into(), "battery_level".into())]
        );
        assert_eq!(
            script.metadata.interface_proxies.get("audio"),
            Some(&"mesh.audio".to_string())
        );
        assert!(script.metadata.interface_event_subscriptions.is_empty());
        assert_eq!(&source[script.span.start..script.span.end], script.source);
    }

    #[test]
    fn event_filter_ignores_template_directives_strings_and_comments() {
        let source = r#"
            <template><box class:on-selected={active} /></template>
            <script lang="luau">
                local active = true
                local hint = "audio.Volume:on()"
                -- audio.events.Volume:subscribe()
                audio.Volume:once()
            </script>
        "#;
        assert!(!may_have_interface_event_subscriptions(source));
        assert!(may_have_interface_event_subscriptions(
            &source.replace(":once()", ": --[[method]] on()")
        ));
    }

    #[test]
    fn derives_interface_event_subscriptions_from_luau_ast() {
        let source = r#"
<template><box /></template>
<script lang="luau">
local audio = require(
  "mesh.audio"
)
local power = import(
  "mesh.power"
)
-- audio.FakeChanged:on(function() end)
local documentation = "power.FakeChanged:on(function() end)"
audio.events.DeviceChanged:subscribe(function(_event) end)
power.BatteryChanged:on(function(_event) end)
audio.VolumeChanged:on(function(_event) end)
</script>
"#;

        let file = parse_component(source).unwrap();
        assert_eq!(
            file.script.unwrap().metadata.interface_event_subscriptions,
            vec![
                ("mesh.audio".into(), "DeviceChanged".into()),
                ("mesh.power".into(), "BatteryChanged".into()),
                ("mesh.audio".into(), "VolumeChanged".into()),
            ]
        );
    }

    #[test]
    fn script_member_accesses_ignore_comments_and_strings() {
        let script = super::parse_luau_script(
            r#"
-- refs.fake.value
local documentation = "refs.fake.value"
local value = refs.real.name
local invalid = refs.real.not_a_field
"#,
        )
        .expect("script parses");

        let paths: Vec<_> = script
            .metadata
            .member_accesses
            .iter()
            .map(|access| access.path.join("."))
            .collect();
        assert!(paths.contains(&"refs.real.name".to_string()));
        assert!(paths.contains(&"refs.real.not_a_field".to_string()));
        assert!(!paths.iter().any(|path| path.contains("fake")));
    }

    #[test]
    fn tooling_parser_retains_completed_blocks_and_partial_luau_ast() {
        let source = r#"
<template><icon ref="known" /></template>
<script lang="luau">
local missing = refs.not_real.width
function unfinished(
"#;

        assert!(matches!(
            parse_component(source),
            Err(ParseError::UnclosedBlock { tag, .. }) if tag == "script"
        ));
        let file = parse_component_for_tooling(source).expect("tooling parser recovers");
        assert!(file.template.is_some());
        assert!(file.script.is_some());
        assert!(
            file.script
                .unwrap()
                .metadata
                .member_accesses
                .iter()
                .any(|access| { access.path == ["refs", "not_real", "width"] })
        );
    }

    #[test]
    fn referenced_identifiers_use_luau_syntax() {
        assert_eq!(
            super::referenced_identifiers(
                r#"value .. object.field .. [=[not_an_identifier]=] -- ignored"#
            ),
            vec!["value", "object"]
        );
    }

    #[test]
    fn parses_component_bind_this_attribute() {
        let source = r#"
<template>
  <AudioSlider bind:this="{audio_slider}" />
</template>
<script lang="luau">
local AudioSlider = require("./audio-slider.mesh")
</script>
"#;
        let file = parse_component(source).unwrap();
        let tmpl = file.template.unwrap();
        match &tmpl.root[0] {
            TemplateNode::Component(component) => {
                assert_eq!(component.name, "AudioSlider");
                assert!(matches!(
                    &component.props[0].value,
                    AttributeValue::InstanceBinding(value) if value == "audio_slider"
                ));
            }
            other => panic!("expected component ref, got {other:?}"),
        }
    }

    #[test]
    fn rejects_api_import_used_as_component_tag() {
        let source = r#"
<template>
  <Audio />
</template>
<script lang="luau">
local Audio = require("mesh.audio")
</script>
"#;
        let err = parse_component(source).unwrap_err();
        assert!(
            err.to_string()
                .contains("component <Audio> refers to interface import"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rejects_duplicate_import_aliases() {
        let source = r#"
<template><box /></template>
<script lang="luau">
local Thing = require("./components/one.mesh")
local Thing = require("./components/two.mesh")
</script>
"#;
        let err = parse_component(source).unwrap_err();
        assert!(
            err.to_string().contains("duplicate import alias `Thing`"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rejects_local_and_module_import_alias_collision() {
        let source = r#"
<template><box /></template>
<script lang="luau">
local Thing = require("./components/thing.mesh")
local Thing = require("@mesh/thing")
</script>
"#;
        let err = parse_component(source).expect_err("cross-kind alias collision accepted");
        assert!(
            err.to_string()
                .contains("collides between local component and module component targets"),
            "unexpected error: {err}"
        );
        assert_eq!(err.category(), ParseDiagnosticCategory::Import);
    }

    #[test]
    fn parse_named_slot() {
        let source = r#"
<template>
  <box>
    <slot extension-point="mesh.settings.page"/>
  </box>
</template>
"#;
        let file = parse_component(source).unwrap();
        let tmpl = file.template.unwrap();
        match &tmpl.root[0] {
            TemplateNode::Element(el) => match &el.children[0] {
                TemplateNode::Slot(slot) => {
                    assert_eq!(slot.extension_point.as_deref(), Some("mesh.settings.page"));
                    assert_eq!(slot.name, None);
                    assert!(!slot.customizable);
                }
                other => panic!("expected slot node, got {other:?}"),
            },
            other => panic!("expected element node, got {other:?}"),
        }
    }

    #[test]
    fn module_path_requires_are_imports_only_under_a_tag_capable_name() {
        let file = parse_component(
            r#"<template><Mixer /></template>
<script lang="luau">
local Mixer = require("@mesh/audio/mixer")
local model = require("@mesh/audio/model")
local Deep = require("@acme/kit/views/deep")
</script>"#,
        )
        .unwrap();
        let targets: Vec<_> = file
            .imports
            .iter()
            .map(|import| (import.alias.as_str(), import.target.clone()))
            .collect();
        assert_eq!(
            targets,
            [
                (
                    "Mixer",
                    ComponentImportTarget::ModulePath {
                        module: "@mesh/audio".into(),
                        path: "mixer".into(),
                    }
                ),
                (
                    "Deep",
                    ComponentImportTarget::ModulePath {
                        module: "@acme/kit".into(),
                        path: "views/deep".into(),
                    }
                ),
            ]
        );
    }

    #[test]
    fn slot_without_extension_point_is_an_outlet_with_fallback_children() {
        let file = parse_component(
            r#"<template><box><slot /><slot name="detail"><text>{empty}</text><Line /></slot></box></template>
<script lang="luau">local Line = require("./line.mesh")
empty = "none"</script>"#,
        )
        .unwrap();
        let template = file.template.as_ref().unwrap();
        assert_eq!(
            crate::template::declared_outlets(&template.root),
            ["default", "detail"]
        );
        let TemplateNode::Element(root) = &template.root[0] else {
            panic!("expected element")
        };
        let TemplateNode::Slot(default) = &root.children[0] else {
            panic!("expected slot")
        };
        assert_eq!(default.outlet_name(), Some("default"));
        assert!(default.children.is_empty());
        let TemplateNode::Slot(detail) = &root.children[1] else {
            panic!("expected slot")
        };
        assert_eq!(detail.outlet_name(), Some("detail"));
        assert_eq!(detail.children.len(), 2);
        // Fallback content is part of this component: its expressions are
        // compiled and its component references are numbered.
        assert!(
            file.template_expressions
                .iter()
                .any(|expression| expression.source() == "empty")
        );
        let TemplateNode::Component(line) = &detail.children[1] else {
            panic!("expected component")
        };
        assert_eq!(line.name, "Line");

        let hosted = parse_component(
            r#"<template><slot extension-point="mesh.settings.page"/></template>"#,
        )
        .unwrap();
        let TemplateNode::Slot(hosted) = &hosted.template.unwrap().root[0] else {
            panic!("expected slot")
        };
        assert_eq!(hosted.outlet_name(), None);

        let error = parse_component(
            r#"<template><slot extension-point="mesh.settings.page"><text>x</text></slot></template>"#,
        )
        .unwrap_err();
        assert!(error.to_string().contains("takes no children"), "{error}");
    }

    #[test]
    fn component_children_record_their_target_slot() {
        let file = parse_component(
            r#"<template>
<Card title={name}>
  <text>{body}</text>
  <Devices slot="detail" />
  <row slot="actions"><button onclick={save} /></row>
  {#if extra}<text>more</text>{/if}
  <slot slot="footer" name="footer" />
  <text slot="default">explicit</text>
</Card>
</template>
<script lang="luau">
local Card = require("./card.mesh")
local Devices = require("./devices.mesh")
</script>"#,
        )
        .unwrap();
        let TemplateNode::Component(card) = &file.template.as_ref().unwrap().root[0] else {
            panic!("expected component")
        };
        assert_eq!(
            card.child_slots,
            [
                None,
                Some("detail".to_string()),
                Some("actions".to_string()),
                None,
                Some("footer".to_string()),
                None,
            ]
        );
        assert_eq!(card.filled_slots(), ["default", "detail", "actions", "footer"]);
        // The target addresses the reference above; it is not a prop or an
        // attribute of the child itself.
        let TemplateNode::Component(devices) = &card.children[1] else {
            panic!("expected component")
        };
        assert!(devices.props.is_empty());
        let TemplateNode::Element(row) = &card.children[2] else {
            panic!("expected element")
        };
        assert!(row.attributes.is_empty());
    }

    #[test]
    fn slot_target_is_rejected_away_from_a_component_child() {
        for source in [
            r#"<template><box><text slot="detail">x</text></box></template>"#,
            r#"<template><Card>{#if on}<text slot="detail">x</text>{/if}</Card></template>
<script lang="luau">local Card = require("./card.mesh")</script>"#,
            r#"<template><Card><box><text slot="detail">x</text></box></Card></template>
<script lang="luau">local Card = require("./card.mesh")</script>"#,
        ] {
            let error = parse_component(source).unwrap_err();
            assert!(
                error.to_string().contains("direct child of a component instance"),
                "{error}"
            );
        }
        let error = parse_component(
            r#"<template><Card><text slot={name}>x</text></Card></template>
<script lang="luau">local Card = require("./card.mesh")</script>"#,
        )
        .unwrap_err();
        assert!(error.to_string().contains("static slot name"), "{error}");
    }

    #[test]
    fn parses_customizable_slot_and_rejects_dynamic_identity() {
        let file = parse_component(
            r#"<template><slot name="start" extension-point="mesh.navigation.item" mode="customizable"/></template>"#,
        )
        .unwrap();
        let TemplateNode::Slot(slot) = &file.template.unwrap().root[0] else {
            panic!("expected slot")
        };
        assert_eq!(slot.name.as_deref(), Some("start"));
        assert!(slot.customizable);

        let error = parse_component(
            r#"<template><slot name={slot_name} extension-point="mesh.navigation.item" mode="customizable"/></template>"#,
        )
        .unwrap_err();
        assert!(error.to_string().contains("must be static"));
    }

    #[test]
    fn padding_property_names_from_lightningcss() {
        // Verify which property names lightningcss emits for the padding variants
        // we use in .mesh components so apply_declaration handles them all.
        let source = r#"
<template><box /></template>
<style>
.box {
    padding: 8px;
    padding-inline: 16px;
    padding-block: 12px;
    padding-top: 4px;
    padding-right: 5px;
    padding-bottom: 6px;
    padding-left: 7px;
}
</style>
"#;
        let file = parse_component(source).unwrap();
        let style = file.style.unwrap();
        let decls = &style.rules[0].declarations;
        let props: Vec<&str> = decls.iter().map(|d| d.property.as_str()).collect();
        // Confirm every declaration landed under a name our style resolver knows.
        let known = [
            "padding",
            "padding-top",
            "padding-right",
            "padding-bottom",
            "padding-left",
            "padding-inline",
            "padding-block",
            "padding-inline-start",
            "padding-inline-end",
            "padding-block-start",
            "padding-block-end",
        ];
        for p in &props {
            assert!(known.contains(p), "unrecognised padding property: {p}");
        }
        // Spot-check that the shorthand emitted individual sides (lightningcss expands it).
        eprintln!("padding properties emitted by lightningcss: {props:?}");
    }

    #[test]
    fn parse_for_loop() {
        let source = r#"
<template>
  <box>
    {#for item in items}
      <text>{item.name}</text>
    {/for}
  </box>
</template>
"#;
        let file = parse_component(source).unwrap();
        let tmpl = file.template.unwrap();
        match &tmpl.root[0] {
            TemplateNode::Element(el) => {
                assert_eq!(el.tag, "box");
                assert_eq!(el.children.len(), 1);
                match &el.children[0] {
                    TemplateNode::For(f) => {
                        assert_eq!(f.item_name, "item");
                        assert_eq!(f.iterable, "items");
                        assert_eq!(f.key, None);
                        assert_eq!(f.children.len(), 1);
                    }
                    other => panic!("expected ForNode, got {other:?}"),
                }
            }
            other => panic!("expected element, got {other:?}"),
        }
    }

    fn element_binding(source: &str, attribute: &str) -> Option<String> {
        let file = parse_component(source).unwrap();
        let template = file.template.unwrap();
        let TemplateNode::Element(element) = &template.root[0] else {
            panic!("expected element");
        };
        assert!(
            !element
                .attributes
                .iter()
                .any(|attr| attr.name.contains(':') && attr.name != "bind:this"),
            "directives must be lowered: {:?}",
            element.attributes
        );
        element
            .attributes
            .iter()
            .find(|attr| attr.name == attribute)
            .map(|attr| match &attr.value {
                AttributeValue::Binding(expression) => expression.clone(),
                other => panic!("expected a binding, got {other:?}"),
            })
    }

    #[test]
    fn class_and_style_directives_lower_to_one_binding() {
        let class = element_binding(
            r#"<template><box class="row é" class:active={selected} class:is-off={not on}/></template>"#,
            "class",
        )
        .unwrap();
        assert_eq!(
            class,
            r#""row \u{e9}" .. ((selected) and " active" or "") .. ((not on) and " is-off" or "")"#
        );

        let style = element_binding(
            r#"<template><box style="padding: 2px" style:background-color={tint}/></template>"#,
            "style",
        )
        .unwrap();
        assert_eq!(
            style,
            r#""padding: 2px; " .. __mesh_style_declaration("background-color", (tint))"#
        );

        let bound = element_binding(
            r#"<template><box class={base} class:on={x}/></template>"#,
            "class",
        )
        .unwrap();
        assert_eq!(bound, r#"((base) or "") .. ((x) and " on" or "")"#);
    }

    #[test]
    fn elements_without_directives_keep_their_attributes() {
        let file =
            parse_component(r#"<template><box class="row" style="gap: 1px"/></template>"#).unwrap();
        let TemplateNode::Element(element) = &file.template.unwrap().root[0] else {
            panic!("expected element");
        };
        assert!(
            element
                .attributes
                .iter()
                .all(|attr| matches!(attr.value, AttributeValue::Static(_)))
        );
    }

    #[test]
    fn malformed_directives_are_rejected() {
        for source in [
            r#"<template><box class:={x}/></template>"#,
            r#"<template><box class:a.b={x}/></template>"#,
            r#"<template><box style:Color={x}/></template>"#,
            r#"<template><box class:on="yes"/></template>"#,
        ] {
            assert!(parse_component(source).is_err(), "{source} should fail");
        }
    }

    #[test]
    fn parse_keyed_for_loop() {
        let file = parse_component(
            r#"<template>{#for item in items key={item.id}}<text>{item.name}</text>{/for}</template>"#,
        )
        .unwrap();
        let template = file.template.unwrap();
        let TemplateNode::For(for_node) = &template.root[0] else {
            panic!("expected ForNode");
        };
        assert_eq!(for_node.item_name, "item");
        assert_eq!(for_node.iterable, "items");
        assert_eq!(for_node.key.as_deref(), Some("item.id"));
    }

    fn parse_for(header: &str) -> Result<crate::ForNode, ParseError> {
        let source = format!("<template>{{#for {header}}}<text>{{item}}</text>{{/for}}</template>");
        let file = parse_component(&source)?;
        let TemplateNode::For(for_node) = file.template.unwrap().root.remove(0) else {
            panic!("expected ForNode");
        };
        Ok(for_node)
    }

    #[test]
    fn for_window_options_parse_in_any_order_with_the_key() {
        for header in [
            "item in items key={item.id} window=48 overscan=5",
            "item in items window=\"48\" overscan=5 key={item.id}",
            "item in items overscan=5 window=48 key={item.id}",
        ] {
            let node = parse_for(header).expect(header);
            assert_eq!(node.iterable, "items", "{header}");
            assert_eq!(node.key.as_deref(), Some("item.id"), "{header}");
            assert_eq!(
                node.window,
                Some(crate::VirtualWindow {
                    item_extent: 48.0,
                    overscan: 5
                }),
                "{header}"
            );
        }
        let node = parse_for("item in items window=32.5").unwrap();
        assert_eq!(node.iterable, "items");
        assert_eq!(node.key, None);
        assert_eq!(node.window.unwrap().item_extent, 32.5);
        assert_eq!(node.window.unwrap().overscan, 3);
    }

    #[test]
    fn for_without_window_options_is_unwindowed_even_when_an_identifier_is_named_window() {
        assert_eq!(parse_for("item in items").unwrap().window, None);
        let node = parse_for("item in window key={item.id}").unwrap();
        assert_eq!(node.iterable, "window");
        assert_eq!(node.window, None);
    }

    #[test]
    fn for_iterable_can_reference_a_variable_named_key() {
        for iterable in ["key or items", "if key == nil then items else key"] {
            let header = format!("item in {iterable} key={{item.id}}");
            let node = parse_for(&header).unwrap();
            assert_eq!(node.iterable, iterable);
            assert_eq!(node.key.as_deref(), Some("item.id"));
        }
    }

    #[test]
    fn windowed_for_requires_exactly_one_root_element() {
        for body in ["", "<text>a</text><text>b</text>"] {
            let source = format!(
                "<template><box>{{#for item in items window=20}}{body}{{/for}}</box></template>"
            );
            let error = parse_component(&source).expect_err("accepted");
            assert!(error.to_string().contains("exactly one root"), "{error}");
        }
        let source = "<template><box>{#for item in items window=20}\n  <text>a</text>\n{/for}</box></template>";
        parse_component(source).expect("surrounding whitespace is not a root");
    }

    #[test]
    fn invalid_for_window_options_are_rejected() {
        for header in [
            "item in items window=0",
            "item in items window=abc",
            "item in items window=-4",
            "item in items overscan=2",
            "item in items window=48 overscan=-1",
            "item in items window=48 overscan=1.5",
        ] {
            assert!(parse_for(header).is_err(), "{header} was accepted");
        }
    }

    #[test]
    fn parse_if_else() {
        let source = r#"
<template>
  <box>
    {#if show}
      <text>visible</text>
    {:else}
      <text>hidden</text>
    {/if}
  </box>
</template>
"#;
        let file = parse_component(source).unwrap();
        let tmpl = file.template.unwrap();
        match &tmpl.root[0] {
            TemplateNode::Element(el) => {
                assert_eq!(el.children.len(), 1);
                match &el.children[0] {
                    TemplateNode::If(n) => {
                        assert_eq!(n.condition, "show");
                        assert_eq!(n.then_children.len(), 1);
                        assert_eq!(n.else_children.len(), 1);
                    }
                    other => panic!("expected IfNode, got {other:?}"),
                }
            }
            other => panic!("expected element, got {other:?}"),
        }
    }

    #[test]
    fn parse_if_elif_else() {
        let source = r#"
<template>
  <box>
    {#if a}
      <text>a</text>
    {:else if b}
      <text>b</text>
    {:else}
      <text>c</text>
    {/if}
  </box>
</template>
"#;
        let file = parse_component(source).unwrap();
        let tmpl = file.template.unwrap();
        let root = match &tmpl.root[0] {
            TemplateNode::Element(el) => el,
            other => panic!("expected element, got {other:?}"),
        };
        // Outer if: condition "a"
        let outer = match &root.children[0] {
            TemplateNode::If(n) => n,
            other => panic!("expected IfNode, got {other:?}"),
        };
        assert_eq!(outer.condition, "a");
        // Else branch is another IfNode (the elif chain)
        assert_eq!(outer.else_children.len(), 1);
        let inner = match &outer.else_children[0] {
            TemplateNode::If(n) => n,
            other => panic!("expected nested IfNode, got {other:?}"),
        };
        assert_eq!(inner.condition, "b");
        assert_eq!(inner.else_children.len(), 1); // the final else
    }

    #[test]
    fn parse_for_inside_if() {
        let source = r#"
<template>
  <box>
    {#if items and #items > 0}
      {#for item in items}
        <text>{item.name}</text>
      {/for}
    {:else}
      <text>empty</text>
    {/if}
  </box>
</template>
"#;
        let file = parse_component(source).unwrap();
        let tmpl = file.template.unwrap();
        let root = match &tmpl.root[0] {
            TemplateNode::Element(el) => el,
            other => panic!("expected element, got {other:?}"),
        };
        let if_node = match &root.children[0] {
            TemplateNode::If(n) => n,
            other => panic!("expected IfNode, got {other:?}"),
        };
        assert_eq!(if_node.condition, "items and #items > 0");
        assert_eq!(if_node.then_children.len(), 1);
        match &if_node.then_children[0] {
            TemplateNode::For(f) => {
                assert_eq!(f.item_name, "item");
                assert_eq!(f.iterable, "items");
            }
            other => panic!("expected ForNode, got {other:?}"),
        }
        assert_eq!(if_node.else_children.len(), 1);
    }

    fn first_element(source: &str) -> crate::template::ElementNode {
        let template = parse_component(source).unwrap().template.unwrap();
        match &template.root[0] {
            TemplateNode::Element(element) => element.clone(),
            other => panic!("expected element, got {other:?}"),
        }
    }

    fn binding(element: &crate::template::ElementNode, name: &str) -> String {
        let attribute = element
            .attributes
            .iter()
            .find(|attribute| attribute.name == name)
            .unwrap_or_else(|| panic!("missing attribute {name}"));
        match &attribute.value {
            AttributeValue::Binding(expression) => expression.clone(),
            other => panic!("expected a binding for {name}, got {other:?}"),
        }
    }

    #[test]
    fn a_leading_length_operator_in_an_attribute_is_an_expression() {
        let element = first_element(
            r#"
<template>
  <text title={#items} value={#list > 0 and #list or 0} label="{#items}"
        count={#if_rows} total={#for_rows + 1}
        size={#if narrow then short else long}>x</text>
</template>
"#,
        );
        assert_eq!(binding(&element, "title"), "#items");
        assert_eq!(binding(&element, "value"), "#list > 0 and #list or 0");
        assert_eq!(binding(&element, "label"), "#items");
        assert_eq!(binding(&element, "count"), "#if_rows");
        assert_eq!(binding(&element, "total"), "#for_rows + 1");
        assert_eq!(binding(&element, "size"), "#if narrow then short else long");
    }

    #[test]
    fn a_leading_length_operator_between_tags_is_an_interpolation() {
        let element = first_element(
            r#"
<template>
  <box>
    <text>{#items}</text>
    <text>{#iffy + #fortune}</text>
    {#if #items > 0}
      <text title={#items}>some</text>
    {/if}
    {#for item in items}
      <text>{#item.name}</text>
    {/for}
  </box>
</template>
"#,
        );
        let text_expression = |node: &TemplateNode| match node {
            TemplateNode::Element(text) => match &text.children[0] {
                TemplateNode::Expr(expr) => expr.expression.clone(),
                other => panic!("expected interpolation, got {other:?}"),
            },
            other => panic!("expected element, got {other:?}"),
        };
        assert_eq!(text_expression(&element.children[0]), "#items");
        assert_eq!(text_expression(&element.children[1]), "#iffy + #fortune");
        let TemplateNode::If(branch) = &element.children[2] else {
            panic!("expected an if block, got {:?}", element.children[2]);
        };
        assert_eq!(branch.condition, "#items > 0");
        let TemplateNode::Element(inner) = &branch.then_children[0] else {
            panic!("expected element inside the if block");
        };
        assert_eq!(binding(inner, "title"), "#items");
        let TemplateNode::For(repeat) = &element.children[3] else {
            panic!("expected a for block, got {:?}", element.children[3]);
        };
        assert_eq!(text_expression(&repeat.children[0]), "#item.name");
    }

    #[test]
    fn malformed_hash_bodies_and_directives_inside_tags_are_rejected() {
        for (source, expected) in [
            ("<template><text>{#each rows}</text></template>", "unknown `#` directive"),
            ("<template><text>{#if}</text></template>", "unknown `#` directive"),
            (
                "<template><text title={/if}>x</text></template>",
                "not allowed inside a tag",
            ),
            (
                "<template><text title={:else}>x</text></template>",
                "not allowed inside a tag",
            ),
            (
                "<template><text title={#if shown}>x</text></template>",
                "malformed Luau interpolation",
            ),
        ] {
            let error = parse_component(source).unwrap_err().to_string();
            assert!(error.contains(expected), "{source}: {error}");
        }
    }

    #[test]
    fn slash_star_is_text_outside_a_style_block() {
        let source = "<template>\n<text>glob /* here</text>\n<input placeholder=\"/home/*\" />\n</template>\n<style>\n/* don't */\ntext { opacity: 1; }\n</style>\n";
        let file = parse_component(source).unwrap();

        assert_eq!(file.blocks.len(), 2);
        assert_eq!(file.style.unwrap().rules.len(), 1);
    }

    #[test]
    fn luau_comments_and_interpolated_strings_do_not_open_a_quote() {
        let source = "<props>\n{\n    -- don't widen\n    width = { type = \"size\", default = \"10px\" },\n}\n</props>\n<template><text>{label}</text></template>\n<script lang=\"luau\">\nlabel = `it's {1}`\n</script>\n<style>\ntext { opacity: 1; }\n</style>\n";
        let file = parse_component(source).unwrap();

        assert_eq!(file.blocks.len(), 4);
        assert_eq!(file.props.unwrap().props.len(), 1);
        assert!(file.script.unwrap().source.contains("`it's {1}`"));
    }

    #[test]
    fn commented_out_markup_does_not_lend_its_span_to_the_next_node() {
        let source = "<template>\n<box>\n<!-- <button onclick={old} title={stale}>hello</button> -->\n<button onclick={current} title={label}>hello</button>\n</box>\n</template>\n<script lang=\"luau\">\nlabel = \"a\"\nstale = \"b\"\nfunction current() end\nfunction old() end\n</script>\n";
        let authored = "<button onclick={current} title={label}>hello</button>";
        let outer = first_element(source);
        let TemplateNode::Element(button) = &outer.children[0] else {
            panic!("expected the button, got {:?}", outer.children[0]);
        };

        assert_eq!(&source[button.span.start..button.span.end], authored);
        assert_eq!(binding(button, "title"), "label");
        let handler = button
            .attributes
            .iter()
            .find(|attribute| attribute.name == "onclick")
            .unwrap();
        assert!(
            matches!(
                &handler.value,
                AttributeValue::EventHandlerExpression { source, .. } if source == "current"
            ),
            "{:?}",
            handler.value
        );
        let TemplateNode::Text(text) = &button.children[0] else {
            panic!("expected text, got {:?}", button.children[0]);
        };
        assert_eq!(
            text.span.start,
            source.find(authored).unwrap() + authored.find("hello").unwrap()
        );
    }

    #[test]
    fn the_editor_parse_returns_the_strict_error_and_the_tooling_component() {
        let sources = [
            "<template><text>{label}</text></template>\n<script lang=\"luau\">\nlabel = 1\n</script>\n<style>\ntext { opacity: 1; }\n</style>\n",
            "<template><box /></template>\n<script lang=\"luau\">\nlocal One = require(\"./one.mesh\")\nlocal One = require(\"./two.mesh\")\n</script>\n",
            "<template><box><text>open</box></template>\n<script lang=\"luau\">\nlabel = 1\n</script>\n",
            "<template><text>{label</text></template>\n<style>\ntext { opacity: 1; }\n</style>\n",
            "<template><box /></template>\n<style>\nbox { opacity: }\n@media (x) { box { opacity: 1; } }\n</style>\n",
            "<props>\n{ width = 3 + 4 }\n</props>\n<template><box /></template>\n",
            "<template><Missing /></template>\n",
            "<template><text>{label}</text></template>\n<style>\ntext { color: prop(absent); }\n</style>\n",
            "<template><box /></template>\n<script lang=\"luau\">\nlocal value = refs.\n",
            "<style>\nbox { opacity: 1; }\n</style>\n",
            "<template><box /></template>\n<unknown></unknown>\n<style>\nbox { opacity: 1; }\n</style>\n",
            "",
        ];
        for source in sources {
            let (component, error) = parse_component_for_editor(source);
            match parse_component_impl(source, true, false) {
                Ok((strict, _)) => {
                    assert!(error.is_none(), "{source}: {error:?}");
                    assert_eq!(format!("{component:?}"), format!("{:?}", Some(strict)));
                }
                Err(strict) => {
                    assert_eq!(format!("{error:?}"), format!("{:?}", Some(strict)), "{source}");
                    assert_eq!(
                        format!("{component:?}"),
                        format!("{:?}", parse_component_for_tooling(source).ok()),
                        "{source}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_malformed_require_keeps_the_other_imports_for_tooling() {
        let source = "<template><Card /></template>\n<script lang=\"luau\">\nlocal Card = require(\"./card.mesh\")\nlocal Other = require(path)\n</script>\n";
        assert!(matches!(
            parse_component(source),
            Err(ParseError::InvalidImport { .. })
        ));

        let (component, error) = parse_component_for_editor(source);
        assert!(matches!(error, Some(ParseError::InvalidImport { .. })));
        let component = component.unwrap();
        assert_eq!(component.imports.len(), 1);
        assert_eq!(component.imports[0].alias, "Card");
        assert!(matches!(
            component.template.unwrap().root[0],
            TemplateNode::Component(_)
        ));
    }

    fn template_nodes(source: &str) -> Vec<TemplateNode> {
        match &parse_component(source).unwrap().template.unwrap().root[0] {
            TemplateNode::Element(element) => element.children.clone(),
            other => panic!("expected element, got {other:?}"),
        }
    }

    fn text_of(node: &TemplateNode) -> (&str, SourceSpan) {
        match node {
            TemplateNode::Text(text) => (text.content.as_str(), text.span),
            other => panic!("expected text, got {other:?}"),
        }
    }

    #[test]
    fn entities_in_template_text_join_the_text_around_them() {
        let source = "<template><text>a &amp; b</text></template>";
        let nodes = template_nodes(source);
        assert_eq!(nodes.len(), 1, "{nodes:?}");
        let (content, span) = text_of(&nodes[0]);
        assert_eq!(content, "a & b");
        assert_eq!(&source[span.start..span.end], "a &amp; b");

        for (authored, expected) in [
            ("&lt;a&gt;", "<a>"),
            ("&quot;q&quot; &apos;s&apos;", "\"q\" 's'"),
            ("&#65;&#x42;&#x1F642;", "AB🙂"),
            ("&amp;", "&"),
            ("  &amp;amp; end  ", "&amp; end"),
            ("x&#160;", "x\u{a0}"),
            ("&#32;x", " x"),
        ] {
            let source = format!("<template><text>{authored}</text></template>");
            let nodes = template_nodes(&source);
            assert_eq!(nodes.len(), 1, "{authored}: {nodes:?}");
            let (content, span) = text_of(&nodes[0]);
            assert_eq!(content, expected, "{authored}");
            assert_eq!(&source[span.start..span.end], authored, "{authored}");
        }
    }

    #[test]
    fn entities_beside_interpolations_keep_spacing_and_spans() {
        let source = "<template><text>{a} &amp; {b}&lt;</text></template>\n<script lang=\"luau\">\na = 1\nb = 2\n</script>\n";
        let nodes = template_nodes(source);
        assert_eq!(nodes.len(), 4, "{nodes:?}");
        let (content, span) = text_of(&nodes[1]);
        assert_eq!(content, " & ");
        assert_eq!(&source[span.start..span.end], " &amp; ");
        let TemplateNode::Expr(second) = &nodes[2] else {
            panic!("expected an interpolation, got {:?}", nodes[2]);
        };
        assert_eq!(&source[second.span.start..second.span.end], "{b}");
        let (content, span) = text_of(&nodes[3]);
        assert_eq!(content, "<");
        assert_eq!(&source[span.start..span.end], "&lt;");
    }

    #[test]
    fn entities_in_attribute_values_are_decoded() {
        let source = "<template><text title=\"a &amp; b &lt;&gt; &quot;&apos; &#65;&#x42;\">x</text></template>";
        let element = first_element(source);
        assert!(
            matches!(
                &element.attributes[0].value,
                AttributeValue::Static(value) if value == "a & b <> \"' AB"
            ),
            "{:?}",
            element.attributes[0].value
        );
    }

    #[test]
    fn an_unknown_entity_is_a_template_error_at_its_source() {
        let source = "<template><text>a &nbsp; b</text></template>";
        let error = parse_component(source).unwrap_err();
        assert!(error.to_string().contains("unknown entity `&nbsp;`"), "{error}");
        let span = error.span();
        assert_eq!(&source[span.start..span.end], "&nbsp;");

        let recovered = parse_component_for_tooling(source).unwrap();
        let TemplateNode::Element(element) = &recovered.template.unwrap().root[0] else {
            panic!("expected the element");
        };
        assert_eq!(text_of(&element.children[0]).0, "a &nbsp; b");
    }
}
