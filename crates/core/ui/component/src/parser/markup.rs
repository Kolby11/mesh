use crate::template::*;
use quick_xml::Reader;
use quick_xml::events::Event;
use std::collections::HashMap;

use super::ParseError;
use super::brace::{self, BraceKind, BraceLex};
use crate::{ComponentImportTarget, SourceSpan};

/// Escape special XML attribute characters in synthetic lowering attributes.
fn xml_attr_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn preprocess_template(source: &str, braces: &BraceLex) -> Result<String, ParseError> {
    #[derive(Clone, Copy)]
    enum Branch {
        Then,
        Else,
    }
    enum Flow {
        If(Branch),
        For,
    }

    let mut output = String::with_capacity(source.len() + 128);
    let mut source_cursor = 0usize;
    let mut markup = MarkupState::default();
    let mut flow = Vec::<Flow>::new();

    for (id, token) in braces.tokens.iter().enumerate() {
        let unchanged = &source[source_cursor..token.span.start];
        output.push_str(unchanged);
        markup.advance(unchanged);

        match &token.kind {
            BraceKind::Expression { .. } if markup.in_tag => {
                if markup.quote.is_none()
                    && source[..token.span.start]
                        .chars()
                        .rev()
                        .find(|ch| !ch.is_whitespace())
                        .is_none_or(|ch| ch != '=')
                {
                    return Err(ParseError::InvalidTemplate {
                        message: "attribute interpolation must follow `=`".into(),
                        span: token.span,
                    });
                }
                let marker = BraceLex::marker(id);
                if markup.quote.is_some() {
                    output.push_str(&BraceLex::quoted_marker(id));
                } else {
                    output.push('"');
                    output.push_str(&marker);
                    output.push('"');
                }
            }
            BraceKind::Expression { .. } => {
                output.push_str(&format!("<mesh-expr data-mesh-id=\"{id}\" />"));
            }
            BraceKind::IfOpen { condition } => {
                if markup.in_tag {
                    return Err(ParseError::InvalidTemplate {
                        message: "control-flow directives cannot appear inside a tag".into(),
                        span: token.span,
                    });
                }
                let close_end = token.matching_end.expect("validated control-flow match");
                let condition = xml_attr_escape(&source[condition.start..condition.end]);
                output.push_str(&format!(
                    "<mesh-if data-mesh-id=\"{id}\" data-mesh-end=\"{close_end}\"><mesh-ifthen data-mesh-condition-id=\"{id}\" condition=\"{condition}\">"
                ));
                flow.push(Flow::If(Branch::Then));
            }
            BraceKind::ForOpen {
                item,
                iterable,
                key,
                window,
            } => {
                if markup.in_tag {
                    return Err(ParseError::InvalidTemplate {
                        message: "control-flow directives cannot appear inside a tag".into(),
                        span: token.span,
                    });
                }
                let close_end = token.matching_end.expect("validated control-flow match");
                let key = key
                    .map(|key| format!(" key=\"{}\"", xml_attr_escape(&source[key.start..key.end])))
                    .unwrap_or_default();
                let window = window
                    .map(|window| {
                        format!(
                            " window=\"{}\" overscan=\"{}\"",
                            window.item_extent, window.overscan
                        )
                    })
                    .unwrap_or_default();
                output.push_str(&format!(
                    "<mesh-for data-mesh-id=\"{id}\" data-mesh-end=\"{close_end}\" item=\"{}\" iterable=\"{}\"{}{}>",
                    xml_attr_escape(item),
                    xml_attr_escape(&source[iterable.start..iterable.end]),
                    key,
                    window,
                ));
                flow.push(Flow::For);
            }
            BraceKind::ElseIf { condition } => {
                let Some(Flow::If(branch)) = flow.last_mut() else {
                    unreachable!("brace parser validates else-if nesting")
                };
                output.push_str(match branch {
                    Branch::Then => "</mesh-ifthen>",
                    Branch::Else => "</mesh-else>",
                });
                let condition = xml_attr_escape(&source[condition.start..condition.end]);
                output.push_str(&format!(
                    "<mesh-ifthen data-mesh-condition-id=\"{id}\" condition=\"{condition}\">"
                ));
                *branch = Branch::Then;
            }
            BraceKind::Else => {
                let Some(Flow::If(branch)) = flow.last_mut() else {
                    unreachable!("brace parser validates else nesting")
                };
                output.push_str(match branch {
                    Branch::Then => "</mesh-ifthen>",
                    Branch::Else => "</mesh-else>",
                });
                output.push_str("<mesh-else>");
                *branch = Branch::Else;
            }
            BraceKind::IfClose => {
                let Some(Flow::If(branch)) = flow.pop() else {
                    unreachable!("brace parser validates if closing")
                };
                output.push_str(match branch {
                    Branch::Then => "</mesh-ifthen></mesh-if>",
                    Branch::Else => "</mesh-else></mesh-if>",
                });
            }
            BraceKind::ForClose => {
                let Some(Flow::For) = flow.pop() else {
                    unreachable!("brace parser validates for closing")
                };
                output.push_str("</mesh-for>");
            }
        }
        source_cursor = token.span.end;
    }

    output.push_str(&source[source_cursor..]);
    if !flow.is_empty() {
        unreachable!("brace parser validates all control-flow closures")
    }
    Ok(output)
}

#[derive(Default)]
struct MarkupState {
    in_tag: bool,
    quote: Option<char>,
}

impl MarkupState {
    fn advance(&mut self, source: &str) {
        let mut cursor = 0;
        while let Some(ch) = source[cursor..].chars().next() {
            if !self.in_tag
                && self.quote.is_none()
                && let Some(length) = brace::literal_section_len(&source[cursor..])
            {
                cursor += length;
                continue;
            }
            cursor += ch.len_utf8();
            if let Some(quote) = self.quote {
                if ch == quote {
                    self.quote = None;
                }
                continue;
            }
            match ch {
                '<' if !self.in_tag => self.in_tag = true,
                '>' if self.in_tag => self.in_tag = false,
                '\'' | '"' if self.in_tag => self.quote = Some(ch),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
pub(super) fn parse_markup(
    source: &str,
    imported_components: &HashMap<String, ComponentImportTarget>,
) -> Result<TemplateBlock, ParseError> {
    parse_markup_at(source, 0, imported_components)
}

pub(super) fn parse_markup_at(
    source: &str,
    source_base: usize,
    imported_components: &HashMap<String, ComponentImportTarget>,
) -> Result<TemplateBlock, ParseError> {
    parse_markup_impl(source, source_base, imported_components, false)
}

/// Parse as much markup as possible for editor tooling. Completed nodes are
/// retained when the user is still typing a closing tag or a later malformed
/// node. Runtime/compiler callers must use [`parse_markup_at`].
pub(super) fn parse_markup_for_tooling_at(
    source: &str,
    source_base: usize,
    imported_components: &HashMap<String, ComponentImportTarget>,
) -> Result<TemplateBlock, ParseError> {
    parse_markup_impl(source, source_base, imported_components, true)
}

fn parse_markup_impl(
    source: &str,
    source_base: usize,
    imported_components: &HashMap<String, ComponentImportTarget>,
    recover: bool,
) -> Result<TemplateBlock, ParseError> {
    let braces = match brace::lex(source) {
        Ok(braces) => braces,
        Err(error) if recover => {
            let cutoff = error.span().start.min(source.len());
            if cutoff < source.len() {
                return parse_markup_impl(
                    &source[..cutoff],
                    source_base,
                    imported_components,
                    true,
                );
            }
            return Ok(TemplateBlock {
                root: Vec::new(),
                span: SourceSpan::new(source_base, source_base + source.len()),
            });
        }
        Err(error) => return Err(error.with_base(source_base)),
    };
    let preprocessed = match preprocess_template(source, &braces) {
        Ok(preprocessed) => preprocessed,
        Err(error) if recover => {
            let cutoff = error.span().start.min(source.len());
            if cutoff < source.len() {
                return parse_markup_impl(
                    &source[..cutoff],
                    source_base,
                    imported_components,
                    true,
                );
            }
            return Ok(TemplateBlock {
                root: Vec::new(),
                span: SourceSpan::new(source_base, source_base + source.len()),
            });
        }
        Err(error) => return Err(error.with_base(source_base)),
    };
    let wrapped = format!("<mesh-root>{}</mesh-root>", preprocessed);
    let mut reader = Reader::from_str(&wrapped);
    reader.config_mut().trim_text(false);

    let mut stack: Vec<OpenNode> = Vec::new();
    let mut root = Vec::new();
    let mut source_cursor = 0usize;

    let mut text_run = TextRun::default();

    loop {
        let event = reader.read_event();
        // Interpolations are synthetic empty XML elements at this stage.
        let before_expr = matches!(
            &event,
            Ok(Event::Empty(next)) if next.name().as_ref() == b"mesh-expr"
        );
        if !matches!(&event, Ok(Event::Text(_) | Event::GeneralRef(_)))
            && let Some(node) = text_run.take(&stack, before_expr)
        {
            push_template_node(&mut stack, &mut root, node);
        }
        match event {
            Ok(Event::Start(event)) => {
                let tag = decode_name(event.name().as_ref());
                if tag == "mesh-root" {
                    continue;
                }
                let node_span = add_base(
                    locate_open_span(source, &tag, &event, &braces, &mut source_cursor),
                    source_base,
                );
                let attrs = match parse_xml_attributes(
                    source,
                    &reader,
                    &event,
                    &braces,
                    source_base,
                    node_span,
                ) {
                    Ok(attrs) => attrs,
                    Err(_error) if recover => break,
                    Err(error) => return Err(error),
                };
                stack.push(OpenNode {
                    tag,
                    attributes: attrs,
                    children: Vec::new(),
                    span: node_span,
                    synthetic_end: event_static_id(&event, "data-mesh-end"),
                });
            }
            Ok(Event::Empty(event)) => {
                let tag = decode_name(event.name().as_ref());
                if tag == "mesh-root" {
                    continue;
                }
                let node_span = add_base(
                    locate_open_span(source, &tag, &event, &braces, &mut source_cursor),
                    source_base,
                );
                let attrs = match parse_xml_attributes(
                    source,
                    &reader,
                    &event,
                    &braces,
                    source_base,
                    node_span,
                ) {
                    Ok(attrs) => attrs,
                    Err(_error) if recover => continue,
                    Err(error) => return Err(error),
                };
                let node = match build_template_node(
                    tag,
                    attrs,
                    Vec::new(),
                    imported_components,
                    source,
                    &braces,
                    source_base,
                    node_span,
                ) {
                    Ok(node) => node,
                    Err(_error) if recover => continue,
                    Err(error) => return Err(error),
                };
                push_template_node(&mut stack, &mut root, node);
            }
            Ok(Event::Text(event)) => {
                let text = event
                    .xml_content()
                    .map_err(|err| ParseError::InvalidTemplate {
                        message: err.to_string(),
                        span: SourceSpan::new(
                            source_base + source_cursor,
                            source_base + source_cursor,
                        ),
                    })?
                    .into_owned();
                let span = locate_text_span(source, &text, &mut source_cursor, source_base);
                text_run.push(&text, span, false);
                continue;
            }
            Ok(Event::GeneralRef(event)) => {
                let name = String::from_utf8_lossy(&event).into_owned();
                let authored = format!("&{name};");
                let span = locate_text_span(source, &authored, &mut source_cursor, source_base);
                match resolve_reference(&name) {
                    Some(character) => {
                        text_run.push(character.encode_utf8(&mut [0; 4]), span, true);
                    }
                    None if recover => text_run.push(&authored, span, true),
                    None => {
                        return Err(ParseError::InvalidTemplate {
                            message: format!(
                                "unknown entity `{authored}`; use `&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;` or a character reference such as `&#160;`"
                            ),
                            span,
                        });
                    }
                }
                continue;
            }
            Ok(Event::CData(event)) => {
                let text = event
                    .xml_content()
                    .map_err(|err| ParseError::InvalidTemplate {
                        message: err.to_string(),
                        span: SourceSpan::new(
                            source_base + source_cursor,
                            source_base + source_cursor,
                        ),
                    })?
                    .into_owned();
                if !text.trim().is_empty() {
                    let span = locate_text_span(source, &text, &mut source_cursor, source_base);
                    push_template_node(
                        &mut stack,
                        &mut root,
                        TemplateNode::Text(TextNode {
                            content: text.trim().to_string(),
                            span,
                        }),
                    );
                }
            }
            Ok(Event::End(event)) => {
                let tag = decode_name(event.name().as_ref());
                if tag == "mesh-root" {
                    break;
                }

                let close_span = locate_close_span(
                    source,
                    &tag,
                    &mut source_cursor,
                    source_base,
                    &braces,
                    stack.last().and_then(|node| node.synthetic_end),
                );
                let Some(open) = stack.pop() else {
                    if recover {
                        break;
                    }
                    return Err(ParseError::UnexpectedClose {
                        tag: tag.clone(),
                        span: close_span,
                    });
                };

                if open.tag != tag {
                    if recover {
                        break;
                    }
                    return Err(ParseError::UnexpectedClose {
                        tag,
                        span: close_span,
                    });
                }

                let node = match build_template_node(
                    open.tag,
                    open.attributes,
                    open.children,
                    imported_components,
                    source,
                    &braces,
                    source_base,
                    SourceSpan::new(open.span.start, close_span.end),
                ) {
                    Ok(node) => node,
                    Err(_error) if recover => continue,
                    Err(error) => return Err(error),
                };
                push_template_node(&mut stack, &mut root, node);
            }
            Ok(Event::Eof) => break,
            Ok(Event::Comment(_))
            | Ok(Event::Decl(_))
            | Ok(Event::PI(_))
            | Ok(Event::DocType(_)) => {}
            Err(_err) if recover => break,
            Err(err) => {
                return Err(ParseError::InvalidTemplate {
                    message: err.to_string(),
                    span: SourceSpan::new(source_base + source_cursor, source_base + source_cursor),
                });
            }
        }
    }

    if !stack.is_empty() && !recover {
        let open = stack.pop().expect("non-empty stack");
        return Err(ParseError::UnclosedBlock {
            tag: open.tag,
            span: open.span,
        });
    }

    if recover {
        let close_span = SourceSpan::new(source_base + source.len(), source_base + source.len());
        while let Some(open) = stack.pop() {
            let children = open.children;
            let node = match build_template_node(
                open.tag,
                open.attributes,
                children.clone(),
                imported_components,
                source,
                &braces,
                source_base,
                SourceSpan::new(open.span.start, close_span.end),
            ) {
                Ok(node) => node,
                Err(_) => {
                    for child in children {
                        push_template_node(&mut stack, &mut root, child);
                    }
                    continue;
                }
            };
            push_template_node(&mut stack, &mut root, node);
        }
    }

    assign_duplicate_component_ordinals(&mut root);
    if !recover {
        reject_unclaimed_slot_targets(&root)?;
    }
    Ok(TemplateBlock {
        root,
        span: SourceSpan::new(source_base, source_base + source.len()),
    })
}

fn visit_component_refs(nodes: &[TemplateNode], visit: &mut impl FnMut(&ComponentRef)) {
    for node in nodes {
        match node {
            TemplateNode::Component(component) => {
                visit(component);
                visit_component_refs(&component.children, visit);
            }
            TemplateNode::Element(element) => visit_component_refs(&element.children, visit),
            TemplateNode::If(if_node) => {
                visit_component_refs(&if_node.then_children, visit);
                visit_component_refs(&if_node.else_children, visit);
            }
            TemplateNode::For(for_node) => visit_component_refs(&for_node.children, visit),
            TemplateNode::Slot(slot) => visit_component_refs(&slot.children, visit),
            TemplateNode::Text(_) | TemplateNode::Expr(_) => {}
        }
    }
}

fn visit_component_refs_mut(nodes: &mut [TemplateNode], visit: &mut impl FnMut(&mut ComponentRef)) {
    for node in nodes {
        match node {
            TemplateNode::Component(component) => {
                visit(component);
                visit_component_refs_mut(&mut component.children, visit);
            }
            TemplateNode::Element(element) => {
                visit_component_refs_mut(&mut element.children, visit);
            }
            TemplateNode::If(if_node) => {
                visit_component_refs_mut(&mut if_node.then_children, visit);
                visit_component_refs_mut(&mut if_node.else_children, visit);
            }
            TemplateNode::For(for_node) => {
                visit_component_refs_mut(&mut for_node.children, visit);
            }
            TemplateNode::Slot(slot) => visit_component_refs_mut(&mut slot.children, visit),
            TemplateNode::Text(_) | TemplateNode::Expr(_) => {}
        }
    }
}

fn assign_duplicate_component_ordinals(nodes: &mut [TemplateNode]) {
    let mut counts = HashMap::<String, usize>::new();
    visit_component_refs(nodes, &mut |component| {
        *counts.entry(component.name.clone()).or_default() += 1;
    });

    let mut seen = HashMap::<String, usize>::new();
    let mut source_ordinal = 0usize;
    visit_component_refs_mut(nodes, &mut |component| {
        component.source_ordinal = source_ordinal;
        source_ordinal += 1;
        if counts.get(&component.name).copied().unwrap_or_default() <= 1 {
            return;
        }
        let ordinal = seen.entry(component.name.clone()).or_default();
        component.duplicate_ordinal = Some(*ordinal);
        *ordinal += 1;
    });
    mark_loop_component_refs(nodes, false);
}

fn mark_loop_component_refs(nodes: &mut [TemplateNode], inside_loop: bool) {
    for node in nodes {
        match node {
            TemplateNode::Component(component) => {
                component.repeated_by_loop = inside_loop;
                mark_loop_component_refs(&mut component.children, inside_loop);
            }
            TemplateNode::Element(element) => {
                mark_loop_component_refs(&mut element.children, inside_loop);
            }
            TemplateNode::If(if_node) => {
                mark_loop_component_refs(&mut if_node.then_children, inside_loop);
                mark_loop_component_refs(&mut if_node.else_children, inside_loop);
            }
            TemplateNode::For(for_node) => mark_loop_component_refs(&mut for_node.children, true),
            TemplateNode::Slot(slot) => mark_loop_component_refs(&mut slot.children, inside_loop),
            TemplateNode::Text(_) | TemplateNode::Expr(_) => {}
        }
    }
}

fn authored_attribute_spans(
    source: &str,
    source_base: usize,
    element: SourceSpan,
    braces: &BraceLex,
) -> HashMap<String, std::collections::VecDeque<SourceSpan>> {
    let bytes = source.as_bytes();
    let mut cursor = element.start.saturating_sub(source_base) + 1;
    let end = element.end.saturating_sub(source_base).min(source.len());
    let mut spans = HashMap::<String, std::collections::VecDeque<SourceSpan>>::new();
    while cursor < end
        && !bytes[cursor].is_ascii_whitespace()
        && !matches!(bytes[cursor], b'>' | b'/')
    {
        cursor += 1;
    }
    while cursor < end {
        while cursor < end && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor == end || matches!(bytes[cursor], b'>' | b'/') {
            break;
        }
        let start = cursor;
        while cursor < end
            && !bytes[cursor].is_ascii_whitespace()
            && !matches!(bytes[cursor], b'=' | b'>' | b'/')
        {
            cursor += 1;
        }
        let name_end = cursor;
        while cursor < end && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if bytes.get(cursor) != Some(&b'=') {
            break;
        }
        cursor += 1;
        while cursor < end && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        let quote = bytes
            .get(cursor)
            .copied()
            .filter(|byte| matches!(byte, b'\'' | b'"'));
        if quote.is_some() {
            cursor += 1;
        }
        while cursor < end {
            if bytes[cursor] == b'{' {
                if let Ok(index) = braces
                    .tokens
                    .binary_search_by_key(&cursor, |token| token.span.start)
                {
                    cursor = braces.tokens[index].span.end;
                    if quote.is_none() {
                        break;
                    }
                    continue;
                }
            }
            if Some(bytes[cursor]) == quote {
                cursor += 1;
                break;
            }
            if quote.is_none()
                && (bytes[cursor].is_ascii_whitespace() || matches!(bytes[cursor], b'>' | b'/'))
            {
                break;
            }
            cursor += 1;
        }
        spans
            .entry(source[start..name_end].to_string())
            .or_default()
            .push_back(SourceSpan::new(source_base + start, source_base + cursor));
    }
    spans
}

fn parse_xml_attributes(
    source: &str,
    reader: &Reader<&[u8]>,
    event: &quick_xml::events::BytesStart<'_>,
    braces: &BraceLex,
    source_base: usize,
    element_span: SourceSpan,
) -> Result<Vec<Attribute>, ParseError> {
    let mut attrs = Vec::new();
    let mut authored_spans = authored_attribute_spans(source, source_base, element_span, braces);

    for attr in event.attributes().with_checks(false) {
        let attr = attr.map_err(|err| ParseError::InvalidTemplate {
            message: err.to_string(),
            span: element_span,
        })?;
        let name = decode_name(attr.key.as_ref());
        let authored_span = authored_spans
            .get_mut(&name)
            .and_then(|spans| spans.pop_front());
        let value = attr
            .decode_and_unescape_value(reader.decoder())
            .map_err(|err| ParseError::InvalidTemplate {
                message: err.to_string(),
                span: element_span,
            })?
            .into_owned();

        let expression = BraceLex::marker_id(&value)
            .map(|id| (id, false))
            .or_else(|| BraceLex::quoted_marker_id(&value).map(|id| (id, true)))
            .and_then(|(id, quoted_expression)| {
                let token = braces.token(id)?;
                let BraceKind::Expression { expression } = &token.kind else {
                    return None;
                };
                // Marker-shaped authored text is a literal: only a brace token
                // inside this attribute's own source produced its marker.
                if authored_span.is_some_and(|span| {
                    source_base + token.span.start < span.start
                        || source_base + token.span.end > span.end
                }) {
                    return None;
                }
                Some((
                    (
                        source[expression.start..expression.end].to_string(),
                        crate::SourceSpan::new(
                            source_base + token.span.start,
                            source_base + token.span.end,
                        ),
                    ),
                    quoted_expression,
                ))
            });
        let quoted_expression = expression
            .as_ref()
            .is_some_and(|(_, quoted_expression)| *quoted_expression);
        let expression = expression.map(|(expression, _)| expression);
        let binding = expression.as_ref().map(|(value, _)| value.as_str());

        let (attr_name, attr_value) = if name == "bind:this" {
            let binding = binding.unwrap_or(value.as_str()).to_string();
            (name, AttributeValue::InstanceBinding(binding))
        } else if let Some(var) = name.strip_prefix("bind:") {
            // bind:value="variable" — two-way binding.
            (
                var.to_string(),
                AttributeValue::TwoWayBinding(binding.unwrap_or(value.as_str()).to_string()),
            )
        } else if is_event_attribute(&name) {
            let handler = binding.unwrap_or(value.as_str()).to_string();
            let span = expression
                .as_ref()
                .map(|(_, span)| *span)
                .unwrap_or(element_span);
            let (compiled, call_binding) = super::handler::compile_handler(&handler, span)?;
            (
                name,
                AttributeValue::EventHandlerExpression {
                    source: handler,
                    expression: compiled,
                    call_binding,
                },
            )
        } else if let Some((expr, _)) = expression.as_ref() {
            // title={expr} or title="{expr}" — dynamic binding, expression inside braces.
            (name, AttributeValue::Binding(expr.clone()))
        } else {
            (name, AttributeValue::Static(value))
        };

        attrs.push(Attribute {
            name: attr_name,
            value: attr_value,
            quoted_expression,
            span: expression
                .as_ref()
                .map(|(_, span)| *span)
                .or(authored_span)
                .or(Some(element_span)),
        });
    }

    desugar_directives(attrs, element_span)
}

/// Lower `class:name={cond}` and `style:prop={value}` into the element's one
/// `class` / `style` binding, so directives reuse ordinary binding evaluation,
/// dependency tracking and retained diffing instead of a second path.
///
/// `class:name` adds `name` while `cond` is truthy. `style:prop` appends
/// `prop: value;` unless `value` is `nil` or `false`, through
/// [`mesh_core_expression::STYLE_DECLARATION_HELPER`] so `value` is evaluated
/// once. Static and bound `class` / `style` values come first, in that order.
fn desugar_directives(
    attrs: Vec<Attribute>,
    element_span: SourceSpan,
) -> Result<Vec<Attribute>, ParseError> {
    if !attrs
        .iter()
        .any(|attr| attr.name.starts_with("class:") || attr.name.starts_with("style:"))
    {
        return Ok(attrs);
    }
    let mut out = Vec::with_capacity(attrs.len());
    let mut class_base: Option<(String, Option<SourceSpan>)> = None;
    let mut style_base: Option<(String, Option<SourceSpan>)> = None;
    let mut class_parts = Vec::new();
    let mut style_parts = Vec::new();
    for attr in attrs {
        let directive = attr
            .name
            .strip_prefix("class:")
            .map(|name| (true, name))
            .or_else(|| attr.name.strip_prefix("style:").map(|name| (false, name)));
        if let Some((is_class, name)) = directive {
            let valid = if is_class {
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
            } else {
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'-')
            };
            if !valid {
                return Err(ParseError::InvalidTemplate {
                    message: format!("invalid directive name `{}`", attr.name),
                    span: attr.span.unwrap_or(element_span),
                });
            }
            let AttributeValue::Binding(expression) = &attr.value else {
                return Err(ParseError::InvalidTemplate {
                    message: format!("`{}` expects an expression in braces", attr.name),
                    span: attr.span.unwrap_or(element_span),
                });
            };
            if is_class {
                class_parts.push(format!("(({expression}) and \" {name}\" or \"\")"));
            } else {
                style_parts.push(format!(
                    "{}(\"{name}\", ({expression}))",
                    mesh_core_expression::STYLE_DECLARATION_HELPER
                ));
            }
            continue;
        }
        let base = match (&attr.name[..], &attr.value) {
            ("class", AttributeValue::Static(value)) => Some(luau_string_literal(value.trim())),
            ("style", AttributeValue::Static(value)) => {
                Some(luau_string_literal(&format!("{}; ", value.trim())))
            }
            ("class", AttributeValue::Binding(expression)) => {
                Some(format!("(({expression}) or \"\")"))
            }
            ("style", AttributeValue::Binding(expression)) => {
                Some(format!("(({expression}) or \"\") .. \"; \""))
            }
            _ => None,
        };
        match (attr.name.as_str(), base) {
            ("class", Some(base)) => class_base = Some((base, attr.span)),
            ("style", Some(base)) => style_base = Some((base, attr.span)),
            _ => out.push(attr),
        }
    }
    for (name, base, parts) in [
        ("class", class_base, class_parts),
        ("style", style_base, style_parts),
    ] {
        if base.is_none() && parts.is_empty() {
            continue;
        }
        let (base, span) = base.unwrap_or_else(|| ("\"\"".into(), None));
        let expression = std::iter::once(base)
            .chain(parts)
            .collect::<Vec<_>>()
            .join(" .. ");
        out.push(Attribute {
            name: name.into(),
            value: AttributeValue::Binding(expression),
            quoted_expression: false,
            span: span.or(Some(element_span)),
        });
    }
    Ok(out)
}

/// An ASCII-only Luau string literal for `value`; template expressions reject
/// non-ASCII source.
fn luau_string_literal(value: &str) -> String {
    let mut literal = String::with_capacity(value.len() + 2);
    literal.push('"');
    for character in value.chars() {
        match character {
            '"' => literal.push_str("\\\""),
            '\\' => literal.push_str("\\\\"),
            ' '..='~' => literal.push(character),
            other => literal.push_str(&format!("\\u{{{:x}}}", u32::from(other))),
        }
    }
    literal.push('"');
    literal
}

/// Whether an attribute name uses component and element event syntax.
pub fn is_event_attribute(name: &str) -> bool {
    name.len() > 2 && name.starts_with("on") && name[2..].chars().all(|c| c.is_ascii_alphabetic())
}

/// Parse a handler call like `func(arg1, arg2)` into handler name and argument list.
/// Returns `None` if the value is a simple handler name without call syntax.
fn build_template_node(
    tag: String,
    attributes: Vec<Attribute>,
    children: Vec<TemplateNode>,
    imported_components: &HashMap<String, ComponentImportTarget>,
    source: &str,
    braces: &BraceLex,
    source_base: usize,
    node_span: SourceSpan,
) -> Result<TemplateNode, ParseError> {
    if tag == "mesh-expr" {
        let id = find_static_attr(&attributes, "data-mesh-id")
            .and_then(|value| value.parse::<usize>().ok())
            .ok_or_else(|| ParseError::InvalidTemplate {
                message: "synthetic interpolation is missing its token id".into(),
                span: node_span,
            })?;
        let token = braces
            .token(id)
            .ok_or_else(|| ParseError::InvalidTemplate {
                message: "synthetic interpolation has an unknown token id".into(),
                span: node_span,
            })?;
        let BraceKind::Expression { expression } = &token.kind else {
            return Err(ParseError::InvalidTemplate {
                message: "synthetic interpolation points to a control-flow token".into(),
                span: node_span,
            });
        };
        return Ok(TemplateNode::Expr(ExprNode {
            expression: source[expression.start..expression.end].to_string(),
            span: add_base(token.span, source_base),
            expression_span: add_base(*expression, source_base),
        }));
    }

    // Control-flow nodes produced by the brace lexer.
    if tag == "mesh-for" {
        let item_name = find_static_attr(&attributes, "item").unwrap_or_default();
        let iterable_text = find_static_attr(&attributes, "iterable").unwrap_or_default();
        let id = synthetic_token_id(&attributes, "data-mesh-id")?;
        let token = braces
            .token(id)
            .ok_or_else(|| ParseError::InvalidTemplate {
                message: "synthetic for-loop has an unknown token id".into(),
                span: node_span,
            })?;
        let BraceKind::ForOpen { iterable, key, .. } = &token.kind else {
            return Err(ParseError::InvalidTemplate {
                message: "synthetic for-loop points to a non-for token".into(),
                span: node_span,
            });
        };
        let close_end = synthetic_end(&attributes, "data-mesh-end")?;
        let window = find_static_attr(&attributes, "window")
            .and_then(|extent| extent.parse::<f32>().ok())
            .map(|item_extent| VirtualWindow {
                item_extent,
                overscan: find_static_attr(&attributes, "overscan")
                    .and_then(|overscan| overscan.parse::<usize>().ok())
                    .unwrap_or(crate::DEFAULT_VIRTUAL_OVERSCAN),
            });
        if window.is_some() {
            let roots = children
                .iter()
                .filter(|child| {
                    !matches!(child, TemplateNode::Text(text) if text.content.trim().is_empty())
                })
                .count();
            if roots != 1 {
                return Err(ParseError::InvalidTemplate {
                    message: "a windowed `#for` must contain exactly one root element, \
                              because every item must span the same `window` extent"
                        .into(),
                    span: node_span,
                });
            }
        }
        return Ok(TemplateNode::For(ForNode {
            item_name,
            iterable: iterable_text,
            span: SourceSpan::new(source_base + token.span.start, source_base + close_end),
            iterable_span: add_base(*iterable, source_base),
            key: find_static_attr(&attributes, "key"),
            key_span: key.map(|key| add_base(key, source_base)),
            window,
            children,
        }));
    }
    if tag == "mesh-if" {
        return Ok(build_if_node(
            attributes,
            children,
            source,
            braces,
            source_base,
            node_span,
        ));
    }
    // mesh-ifthen / mesh-else remain as Element so build_if_node can extract them.
    if tag == "mesh-ifthen" || tag == "mesh-else" {
        return Ok(TemplateNode::Element(ElementNode {
            tag,
            tag_kind: crate::template::SourceTag::Unknown,
            attributes,
            children,
            span: node_span,
        }));
    }

    if tag == "slot" {
        let static_slot_attr = |name: &str| -> Result<Option<String>, ParseError> {
            let Some(attribute) = attributes.iter().find(|attribute| attribute.name == name) else {
                return Ok(None);
            };
            match &attribute.value {
                AttributeValue::Static(value) => Ok(Some(value.clone())),
                _ => Err(ParseError::InvalidTemplate {
                    message: format!("<slot> attribute '{name}' must be static"),
                    span: node_span,
                }),
            }
        };
        let extension_point = static_slot_attr("extension-point")?;
        let name = static_slot_attr("name")?;
        let mode = static_slot_attr("mode")?;
        let forward_to = static_slot_attr("slot")?;
        if extension_point.is_some() && !children.is_empty() {
            return Err(ParseError::InvalidTemplate {
                message: "an extension-point <slot> takes no children; fallback content \
                          belongs to a slot without `extension-point`"
                    .into(),
                span: node_span,
            });
        }
        let customizable = match mode.as_deref().unwrap_or("automatic") {
            "automatic" => false,
            "customizable" => true,
            other => {
                return Err(ParseError::InvalidTemplate {
                    message: format!(
                        "<slot> mode must be 'automatic' or 'customizable', got '{other}'"
                    ),
                    span: node_span,
                });
            }
        };
        if customizable && name.as_ref().is_none_or(|name| name.trim().is_empty()) {
            return Err(ParseError::InvalidTemplate {
                message: "a customizable <slot> requires a non-empty static name".into(),
                span: node_span,
            });
        }

        return Ok(TemplateNode::Slot(SlotNode {
            extension_point,
            name,
            customizable,
            forward_to,
            children,
            span: node_span,
        }));
    }

    let tag_kind = crate::template::SourceTag::from_tag_name(&tag);
    if tag_kind != crate::template::SourceTag::Unknown {
        return Ok(TemplateNode::Element(ElementNode {
            tag,
            tag_kind,
            attributes,
            children,
            span: node_span,
        }));
    }

    if is_reserved_pascal_primitive(&tag) {
        return Err(ParseError::InvalidTemplate {
            message: format!(
                "built-in UI tag <{tag}> must be lowercase; use <{}> instead",
                lowercase_primitive_name(&tag)
            ),
            span: node_span,
        });
    }

    if tag.chars().next().is_some_and(char::is_uppercase) {
        match imported_components.get(&tag) {
            Some(
                ComponentImportTarget::ComponentLocal(_)
                | ComponentImportTarget::ComponentModule(_)
                | ComponentImportTarget::ModulePath { .. },
            ) => {}
            Some(ComponentImportTarget::InterfaceApi { interface, .. }) => {
                return Err(ParseError::InvalidTemplate {
                    message: format!(
                        "component <{tag}> refers to interface import `{interface}`; component tags must use mounted component definitions, not service/interface instances"
                    ),
                    span: node_span,
                });
            }
            None => {
                return Err(ParseError::InvalidTemplate {
                    message: format!(
                        "component <{tag}> is not imported; add `local {tag} = require(\"...\")` to the script block"
                    ),
                    span: node_span,
                });
            }
        }
        let mut children = children;
        let child_slots = children
            .iter_mut()
            .map(claim_slot_target)
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(TemplateNode::Component(ComponentRef {
            name: tag,
            source_ordinal: 0,
            duplicate_ordinal: None,
            repeated_by_loop: false,
            props: attributes,
            children,
            child_slots,
            span: node_span,
        }));
    }

    Err(ParseError::InvalidTemplate {
        message: format!(
            "unknown UI tag <{tag}>; use lowercase MESH primitives like <box>, <row>, <column>, <text>, <button>, <input>, <text-input>, <slider>, <icon>, or a PascalCase custom component tag"
        ),
        span: node_span,
    })
}

/// Remove the `slot="name"` target from a direct child of a component
/// reference. The attribute addresses the enclosing reference, so it never
/// reaches the child as a prop or an element attribute.
fn claim_slot_target(child: &mut TemplateNode) -> Result<Option<String>, ParseError> {
    let (attributes, span) = match child {
        TemplateNode::Element(element) => (&mut element.attributes, element.span),
        TemplateNode::Component(component) => (&mut component.props, component.span),
        TemplateNode::Slot(slot) => return Ok(normalize_slot_target(slot.forward_to.take())),
        _ => return Ok(None),
    };
    let Some(index) = attributes.iter().position(|attribute| attribute.name == "slot") else {
        return Ok(None);
    };
    let attribute = attributes.remove(index);
    match attribute.value {
        AttributeValue::Static(name) if !name.trim().is_empty() => {
            Ok(normalize_slot_target(Some(name)))
        }
        _ => Err(ParseError::InvalidTemplate {
            message: "`slot` must be a non-empty static slot name".into(),
            span: attribute.span.unwrap_or(span),
        }),
    }
}

fn normalize_slot_target(name: Option<String>) -> Option<String> {
    name.map(|name| name.trim().to_owned())
        .filter(|name| name != crate::template::DEFAULT_SLOT)
}

/// A `slot` target is consumed by the component reference directly above it.
/// One left on a node means it sits anywhere else.
fn reject_unclaimed_slot_targets(nodes: &[TemplateNode]) -> Result<(), ParseError> {
    for node in nodes {
        let (stray, children): (Option<SourceSpan>, &[TemplateNode]) = match node {
            TemplateNode::Element(element) => (
                element
                    .attributes
                    .iter()
                    .find(|attribute| attribute.name == "slot")
                    .map(|attribute| attribute.span.unwrap_or(element.span)),
                &element.children,
            ),
            TemplateNode::Component(component) => (
                component
                    .props
                    .iter()
                    .find(|attribute| attribute.name == "slot")
                    .map(|attribute| attribute.span.unwrap_or(component.span)),
                &component.children,
            ),
            TemplateNode::Slot(slot) => (slot.forward_to.as_ref().map(|_| slot.span), &slot.children),
            TemplateNode::If(branch) => {
                reject_unclaimed_slot_targets(&branch.then_children)?;
                (None, &branch.else_children)
            }
            TemplateNode::For(repeat) => (None, &repeat.children),
            TemplateNode::Text(_) | TemplateNode::Expr(_) => continue,
        };
        if let Some(span) = stray {
            return Err(ParseError::InvalidTemplate {
                message: "`slot` is only valid on a direct child of a component instance; \
                          a child inside `{#if}` or `{#for}` goes to the default slot"
                    .into(),
                span,
            });
        }
        reject_unclaimed_slot_targets(children)?;
    }
    Ok(())
}

fn is_reserved_pascal_primitive(tag: &str) -> bool {
    matches!(
        tag,
        "Panel"
            | "Row"
            | "Column"
            | "Grid"
            | "Stack"
            | "ScrollView"
            | "ScrollArea"
            | "Spacer"
            | "Divider"
            | "Separator"
            | "Section"
            | "Header"
            | "Footer"
            | "Group"
            | "FormRow"
            | "Text"
            | "Label"
            | "Icon"
            | "Image"
            | "Badge"
            | "Progress"
            | "Meter"
            | "Shape"
            | "Tooltip"
            | "Avatar"
            | "Shortcut"
            | "Button"
            | "IconButton"
            | "ToggleButton"
            | "CommandButton"
            | "LinkButton"
            | "Input"
            | "TextArea"
            | "TextInput"
            | "PasswordInput"
            | "SearchInput"
            | "Search"
            | "Password"
            | "NumberInput"
            | "Stepper"
            | "EmailInput"
            | "UrlInput"
            | "Slider"
            | "Select"
            | "Option"
            | "Switch"
            | "Checkbox"
            | "Radio"
            | "RadioGroup"
            | "SegmentedControl"
            | "Menu"
            | "MenuItem"
            | "CommandItem"
            | "PreferenceRow"
            | "Popover"
            | "Dialog"
            | "Sheet"
            | "Tabs"
            | "Tab"
            | "Accordion"
            | "Details"
            | "List"
            | "ListItem"
            | "Table"
            | "Cell"
            | "Tree"
            | "EmptyState"
            | "Slot"
            | "Surface"
            | "Widget"
    )
}

fn lowercase_primitive_name(tag: &str) -> &'static str {
    match tag {
        "ScrollView" => "scroll-view",
        "ScrollArea" => "scroll-area",
        "IconButton" => "icon-button",
        "ToggleButton" => "toggle-button",
        "CommandButton" => "command-button",
        "LinkButton" => "link-button",
        "TextArea" => "textarea",
        "TextInput" => "text-input",
        "PasswordInput" => "password-input",
        "SearchInput" => "search-input",
        "RadioGroup" => "radio-group",
        "SegmentedControl" => "segmented-control",
        "MenuItem" => "menu-item",
        "CommandItem" => "command-item",
        "PreferenceRow" => "preference-row",
        "FormRow" => "form-row",
        "NumberInput" => "number-input",
        "EmptyState" => "empty-state",
        "EmailInput" => "email-input",
        "UrlInput" => "url-input",
        "Grid" => "grid",
        "ListItem" => "list-item",
        "Divider" => "divider",
        "Section" => "section",
        "Header" => "header",
        "Footer" => "footer",
        "Group" => "group",
        "Badge" => "badge",
        "Progress" => "progress",
        "Meter" => "meter",
        "Shape" => "shape",
        "Tooltip" => "tooltip",
        "Avatar" => "avatar",
        "Shortcut" => "shortcut",
        "Search" => "search",
        "Password" => "password",
        "Stepper" => "stepper",
        "Select" => "select",
        "Option" => "option",
        "Radio" => "radio",
        "Menu" => "menu",
        "Popover" => "popover",
        "Dialog" => "dialog",
        "Sheet" => "sheet",
        "Tabs" => "tabs",
        "Tab" => "tab",
        "Accordion" => "accordion",
        "Details" => "details",
        "Table" => "table",
        "Cell" => "cell",
        "Tree" => "tree",
        "Panel" => "panel",
        "Row" => "row",
        "Column" => "column",
        "Stack" => "stack",
        "Spacer" => "spacer",
        "Separator" => "separator",
        "Text" => "text",
        "Label" => "label",
        "Icon" => "icon",
        "Image" => "image",
        "Button" => "button",
        "Input" => "input",
        "Slider" => "slider",
        "Switch" => "switch",
        "Checkbox" => "checkbox",
        "List" => "list",
        "Slot" => "slot",
        "Surface" => "surface",
        "Widget" => "widget",
        _ => "unknown",
    }
}

/// Build a nested `IfNode` tree from the `mesh-ifthen` / `mesh-else` children
/// that `preprocess_control_flow` placed inside a `mesh-if` element.
///
/// Multiple `mesh-ifthen` branches are folded into a chain of nested `IfNode`s
/// so that `{:else if}` is handled correctly.
fn build_if_node(
    attributes: Vec<Attribute>,
    children: Vec<TemplateNode>,
    _source: &str,
    braces: &BraceLex,
    source_base: usize,
    node_span: SourceSpan,
) -> TemplateNode {
    let outer_id = synthetic_token_id(&attributes, "data-mesh-id").unwrap_or_default();
    let outer = braces.token(outer_id);
    let outer_span = outer
        .and_then(|token| {
            token
                .matching_end
                .map(|end| SourceSpan::new(token.span.start, end))
        })
        .map(|span| add_base(span, source_base))
        .unwrap_or_else(|| SourceSpan::new(source_base, source_base));

    let mut branches: Vec<(String, SourceSpan, Vec<TemplateNode>)> = Vec::new();
    let mut else_children: Vec<TemplateNode> = Vec::new();

    for child in children {
        match child {
            TemplateNode::Element(el) if el.tag == "mesh-ifthen" => {
                let cond = find_static_attr(&el.attributes, "condition").unwrap_or_default();
                let condition_id =
                    synthetic_token_id(&el.attributes, "data-mesh-condition-id").ok();
                let condition_span = condition_id
                    .and_then(|id| braces.token(id))
                    .and_then(|token| match &token.kind {
                        BraceKind::IfOpen { condition } | BraceKind::ElseIf { condition } => {
                            Some(add_base(*condition, source_base))
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| SourceSpan::new(source_base, source_base));
                branches.push((cond, condition_span, el.children));
            }
            TemplateNode::Element(el) if el.tag == "mesh-else" => {
                else_children = el.children;
            }
            _ => {}
        }
    }

    if branches.is_empty() {
        return TemplateNode::Element(ElementNode {
            tag: "box".into(),
            tag_kind: crate::template::SourceTag::Box,
            attributes: vec![],
            children: else_children,
            span: node_span,
        });
    }

    // Fold branches from last to first into a nested IfNode chain.
    let mut current_else = else_children;
    for (cond, condition_span, then_children) in branches.into_iter().rev() {
        let node = TemplateNode::If(IfNode {
            condition: cond,
            span: outer_span,
            condition_span,
            then_children,
            else_children: current_else,
        });
        current_else = vec![node];
    }

    current_else.remove(0)
}

fn synthetic_token_id(attrs: &[Attribute], name: &str) -> Result<usize, ParseError> {
    find_static_attr(attrs, name)
        .and_then(|value| value.parse::<usize>().ok())
        .ok_or_else(|| ParseError::InvalidTemplate {
            message: format!("synthetic node is missing `{name}`"),
            span: attrs
                .iter()
                .find(|attribute| attribute.name == name)
                .map(|attribute| attribute.span.unwrap_or_default())
                .unwrap_or_default(),
        })
}

fn synthetic_end(attrs: &[Attribute], name: &str) -> Result<usize, ParseError> {
    synthetic_token_id(attrs, name)
}

fn add_base(span: SourceSpan, base: usize) -> SourceSpan {
    SourceSpan::new(base + span.start, base + span.end)
}

fn find_static_attr(attrs: &[Attribute], name: &str) -> Option<String> {
    attrs
        .iter()
        .find(|a| a.name == name)
        .and_then(|a| match &a.value {
            AttributeValue::Static(v) => Some(v.clone()),
            _ => None,
        })
}

fn push_template_node(stack: &mut [OpenNode], root: &mut Vec<TemplateNode>, node: TemplateNode) {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
    } else {
        root.push(node);
    }
}

/// Adjacent text and entity references between two tags, joined into the one
/// text node the author wrote. quick-xml reports each reference on its own.
#[derive(Default)]
struct TextRun {
    content: String,
    span: Option<SourceSpan>,
    /// Bytes of `content` that came from references. Trimming stops at them:
    /// `&#160;` is whitespace the author asked for.
    references: Option<(usize, usize)>,
}

impl TextRun {
    fn push(&mut self, text: &str, span: SourceSpan, reference: bool) {
        if reference {
            let start = self.references.map_or(self.content.len(), |(start, _)| start);
            self.references = Some((start, self.content.len() + text.len()));
        }
        self.content.push_str(text);
        self.span = Some(match self.span {
            Some(run) => SourceSpan::new(run.start, span.end.max(run.end)),
            None => span,
        });
    }

    /// The text node for the run, if it holds more than layout whitespace. A
    /// space beside an interpolation is kept, as one space.
    fn take(&mut self, stack: &[OpenNode], before_expr: bool) -> Option<TemplateNode> {
        let run = std::mem::take(self);
        let span = run.span?;
        let text = run.content.as_str();
        let (first_kept, last_kept) = run.references.unwrap_or((text.len(), 0));
        let start = (text.len() - text.trim_start().len()).min(first_kept);
        let kept_end = text.trim_end().len().max(last_kept);
        let trimmed = &text[start..kept_end.max(start)];

        let previous = stack.last().and_then(|parent| parent.children.last());
        let after_expr = matches!(previous, Some(TemplateNode::Expr(_)));
        let leading = after_expr && start > 0;
        let trailing = before_expr && kept_end < text.len();
        if trimmed.is_empty() && !(leading && trailing) {
            return None;
        }
        let mut content = String::new();
        if leading {
            content.push(' ');
        }
        content.push_str(trimmed);
        if trailing && !trimmed.is_empty() {
            content.push(' ');
        }
        Some(TemplateNode::Text(TextNode { content, span }))
    }
}

/// The character an XML predefined entity or character reference stands for.
fn resolve_reference(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix('x') {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code).filter(|character| *character != '\0');
    }
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => None,
    }
}

/// First `needle` at or after `from` that is not inside an XML comment, nor
/// inside a CDATA section when `skip_cdata` is set. quick-xml reports no
/// markup from either, so commented-out markup must not be taken for the node
/// being located. Falls back to the plain first match.
fn find_authored(source: &str, from: usize, needle: &str, skip_cdata: bool) -> Option<usize> {
    let mut cursor = from;
    while let Some(found) = source[cursor..].find(needle).map(|at| cursor + at) {
        let comment = source[cursor..found].find("<!--");
        let cdata = skip_cdata
            .then(|| source[cursor..found].find("<![CDATA["))
            .flatten();
        let Some(section) = [comment, cdata].into_iter().flatten().min() else {
            return Some(found);
        };
        let section = cursor + section;
        cursor = section + brace::literal_section_len(&source[section..])?;
    }
    source[from..].find(needle).map(|at| from + at)
}

fn locate_open_span(
    source: &str,
    tag: &str,
    event: &quick_xml::events::BytesStart<'_>,
    braces: &BraceLex,
    cursor: &mut usize,
) -> SourceSpan {
    if let Some(id) = event_static_id(event, "data-mesh-id")
        && let Some(token) = braces.token(id)
    {
        *cursor = token.span.end;
        let end = token.matching_end.unwrap_or(token.span.end);
        return token_span(token.span.start, end);
    }
    if let Some(id) = event_static_id(event, "data-mesh-condition-id")
        && let Some(token) = braces.token(id)
    {
        *cursor = token.span.end;
        return token_span(token.span.start, token.span.end);
    }
    let needle = format!("<{tag}");
    if let Some(start) = find_authored(source, *cursor, &needle, true) {
        let end = super::find_tag_end(source, start + 1)
            .map(|end| end + 1)
            .unwrap_or(start + needle.len());
        *cursor = end;
        return token_span(start, end);
    }
    token_span(*cursor, *cursor)
}

fn locate_close_span(
    source: &str,
    tag: &str,
    cursor: &mut usize,
    source_base: usize,
    braces: &BraceLex,
    synthetic_end: Option<usize>,
) -> SourceSpan {
    if let Some(end) = synthetic_end {
        let is_expected_close = |token: &&brace::BraceToken| {
            matches!(
                (&token.kind, tag),
                (BraceKind::IfClose, "mesh-if") | (BraceKind::ForClose, "mesh-for")
            ) && token.span.end == end
        };
        if let Some(token) = braces.tokens.iter().find(is_expected_close) {
            *cursor = token.span.end;
            return SourceSpan::new(source_base + token.span.start, source_base + token.span.end);
        }
    }
    let needle = format!("</{tag}>");
    if let Some(start) = find_authored(source, *cursor, &needle, true) {
        let end = start + needle.len();
        *cursor = end;
        return SourceSpan::new(source_base + start, source_base + end);
    }
    SourceSpan::new(source_base + *cursor, source_base + *cursor)
}

fn locate_text_span(
    source: &str,
    text: &str,
    cursor: &mut usize,
    source_base: usize,
) -> SourceSpan {
    if let Some(start) = find_authored(source, *cursor, text, false) {
        let end = start + text.len();
        *cursor = end;
        return SourceSpan::new(source_base + start, source_base + end);
    }
    let start = *cursor;
    SourceSpan::new(
        source_base + start,
        source_base + start + text.len().min(source.len() - start),
    )
}

fn event_static_id(event: &quick_xml::events::BytesStart<'_>, name: &str) -> Option<usize> {
    event
        .attributes()
        .with_checks(false)
        .filter_map(Result::ok)
        .find_map(|attr| {
            (decode_name(attr.key.as_ref()) == name)
                .then(|| String::from_utf8_lossy(attr.value.as_ref()).parse().ok())
                .flatten()
        })
}

fn token_span(start: usize, end: usize) -> SourceSpan {
    SourceSpan::new(start, end)
}

fn decode_name(name: &[u8]) -> String {
    String::from_utf8_lossy(name).into_owned()
}

struct OpenNode {
    tag: String,
    attributes: Vec<Attribute>,
    children: Vec<TemplateNode>,
    span: SourceSpan,
    synthetic_end: Option<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_preprocessing_preserves_utf8_text_and_attributes() {
        let template = parse_markup(
            r#"<text aria-label="Slovenčina">Slovenčina</text>"#,
            &HashMap::new(),
        )
        .expect("Unicode template parses");

        let TemplateNode::Element(text) = &template.root[0] else {
            panic!("expected text element");
        };
        assert_eq!(
            find_static_attr(&text.attributes, "aria-label").as_deref(),
            Some("Slovenčina")
        );
        let [TemplateNode::Text(content)] = text.children.as_slice() else {
            panic!("expected literal text child");
        };
        assert_eq!(content.content, "Slovenčina");
    }

    #[test]
    fn inline_expressions_keep_word_boundaries_and_tight_punctuation() {
        let template = parse_markup(
            "<text>{n} cores · {threads} {unit}!</text>",
            &HashMap::new(),
        )
        .unwrap();
        let TemplateNode::Element(text) = &template.root[0] else {
            panic!("text element")
        };
        let literals: Vec<_> = text
            .children
            .iter()
            .filter_map(|child| match child {
                TemplateNode::Text(text) => Some(text.content.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(literals, [" cores · ", " ", "!"]);
    }

    #[test]
    fn planned_native_tags_parse_as_elements() {
        let template = parse_markup(
            r#"<grid><segmented-control /><empty-state /></grid>"#,
            &HashMap::new(),
        )
        .expect("template parses");

        let TemplateNode::Element(grid) = &template.root[0] else {
            panic!("expected grid element");
        };
        assert_eq!(grid.tag_kind, SourceTag::Grid);
        let TemplateNode::Element(segmented) = &grid.children[0] else {
            panic!("expected segmented-control element");
        };
        assert_eq!(segmented.tag_kind, SourceTag::SegmentedControl);
        let TemplateNode::Element(empty_state) = &grid.children[1] else {
            panic!("expected empty-state element");
        };
        assert_eq!(empty_state.tag_kind, SourceTag::EmptyState);
    }

    #[test]
    fn braces_and_quotes_inside_comments_and_cdata_are_literal() {
        let source = r#"<!-- {#if broken } don't { --><box title="{label}"><![CDATA[{not an expression} }]]><text>{value}</text></box>"#;
        let template = parse_markup(source, &HashMap::new()).expect("template parses");

        let [TemplateNode::Element(boxed)] = template.root.as_slice() else {
            panic!("expected one box element, got {:?}", template.root);
        };
        let title = boxed
            .attributes
            .iter()
            .find(|attribute| attribute.name == "title")
            .expect("title attribute");
        assert!(
            matches!(title.value, AttributeValue::Binding(ref expression) if expression == "label"),
            "{:?}",
            title.value
        );
        let box_start = source.find("<box").unwrap();
        assert_eq!(boxed.span.start, box_start);
        let [
            TemplateNode::Text(cdata),
            TemplateNode::Element(text),
        ] = boxed.children.as_slice()
        else {
            panic!("expected CDATA text then a text element: {:?}", boxed.children);
        };
        assert_eq!(cdata.content, "{not an expression} }");
        assert!(
            matches!(text.children.as_slice(), [TemplateNode::Expr(_)]),
            "{:?}",
            text.children
        );
    }

    #[test]
    fn marker_shaped_attribute_text_stays_static() {
        let source = r#"<box title="__mesh_expr_0__" label="__mesh_quoted_expr_0__" tooltip="{hint}" />"#;
        let template = parse_markup(source, &HashMap::new()).expect("template parses");
        let TemplateNode::Element(boxed) = &template.root[0] else {
            panic!("expected box element");
        };
        let value = |name: &str| {
            &boxed
                .attributes
                .iter()
                .find(|attribute| attribute.name == name)
                .unwrap()
                .value
        };
        assert!(matches!(value("title"), AttributeValue::Static(text) if text == "__mesh_expr_0__"));
        assert!(
            matches!(value("label"), AttributeValue::Static(text) if text == "__mesh_quoted_expr_0__")
        );
        assert!(matches!(value("tooltip"), AttributeValue::Binding(expression) if expression == "hint"));
    }

    #[test]
    fn generated_template_tags_are_reserved() {
        for source in [
            r#"<mesh-expr data-mesh-id="0" />"#,
            r#"<box><mesh-if data-mesh-id="0"></mesh-if></box>"#,
            "<mesh-root/>",
        ] {
            let error = parse_markup(source, &HashMap::new())
                .expect_err("reserved tag must be rejected")
                .to_string();
            assert!(error.contains("reserved"), "{error}");
        }
        parse_markup("<mesh-expression-like />", &HashMap::new()).ok();
    }

    #[test]
    fn reserved_pascal_primitives_report_lowercase_element_names() {
        let err = parse_markup("<SegmentedControl />", &HashMap::new())
            .expect_err("PascalCase primitive should be rejected")
            .to_string();

        assert!(err.contains("built-in UI tag <SegmentedControl> must be lowercase"));
        assert!(err.contains("<segmented-control>"));
    }
}
