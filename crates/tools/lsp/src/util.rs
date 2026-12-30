use full_moon::{
    LuaVersion,
    tokenizer::{Lexer, LexerResult, Symbol, TokenType},
};
use tower_lsp::lsp_types::Position;

use crate::document::Document;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Template,
    Script,
    Style,
    I18n,
    TopLevel,
}

#[derive(Debug, Clone)]
pub struct BlockLocation<'a> {
    pub block: Block,
    pub content: &'a str,
    /// Byte offset of the cursor within the block's content.
    pub offset_in_block: usize,
}

#[derive(Debug, Clone)]
pub enum TemplateContext {
    TagName { partial: String },
    AttrName { tag: String },
    AttrValue { tag: String, attr: String },
    Expr,
    Content,
}

#[derive(Debug, Clone)]
pub enum StyleContext {
    Property,
    Value { property: String },
    Variable { prefix: String },
    Prop { prefix: String },
    Selector,
    /// After `host::` in a selector: a control part name. `host` is the
    /// selector's element tag, when it names one.
    Part { host: Option<String> },
    /// After `@` where a rule may start: an at-rule name.
    AtRule { prefix: String },
    /// Inside the parentheses of `@context (…)` or `@container (…)`: a key
    /// when `key` is `None`, otherwise a value for that key.
    AtRulePrelude { rule: String, key: Option<String> },
}

#[derive(Debug, Clone)]
pub enum ScriptContext {
    FunctionName { prefix: String },
    ScriptLibrary { path: String },
    /// Cursor is after `mesh.` — prefix is what was typed after the dot.
    MeshApi {
        prefix: String,
    },
    /// Cursor is after `refs.` or a partial `refs.<name>`.
    Refs {
        prefix: String,
    },
    /// Cursor is after `refs.<name>.`.
    RefMember {
        ref_name: String,
        prefix: String,
    },
    /// Cursor is after a Lua variable known to hold an element ref, e.g. `node.`
    /// after `local node = refs.panel`.
    ElementRefAliasMember {
        alias: String,
        prefix: String,
    },
    /// Cursor is after `event.current_target.`.
    EventCurrentTarget {
        prefix: String,
    },
    /// Cursor is after `mesh.service.bind("` / `mesh.service.on("`.
    ServiceName,
    /// Cursor is inside the first string argument of `require(...)` / `import(...)`.
    /// Completes module specifiers (host APIs, interfaces, components).
    ImportSpecifier {
        prefix: String,
    },
    /// Cursor is inside a name argument of `import("<specifier>", "<name>...`.
    /// Completes the named members exported by `specifier`.
    ImportMember {
        specifier: String,
        prefix: String,
    },
    /// Cursor is after `<proxy_var>.` where `proxy_var` is bound to an interface via `require`.
    InterfaceProxy {
        /// The Lua variable name that holds the proxy (e.g. "audio").
        var_name: String,
        /// Characters typed after the dot so far (may be empty).
        prefix: String,
    },
    /// Cursor is after `<var>.` where `var` is a `bind:this={var}` component
    /// instance. Completes the child's base element fields plus its exported
    /// (public) variables and functions.
    ComponentInstanceMember {
        /// The Lua variable name bound to the mounted component instance.
        var_name: String,
        /// Characters typed after the dot so far (may be empty).
        prefix: String,
    },
    /// Cursor is after `props.` in a component script.
    Props {
        prefix: String,
    },
    General,
}

/// Convert an LSP Position (0-based line + UTF-16 character units) to a byte
/// offset in the UTF-8 source.
pub fn position_to_offset(source: &str, pos: Position) -> usize {
    let mut current_line = 0u32;
    let mut line_byte_start = 0;

    for (i, ch) in source.char_indices() {
        if current_line == pos.line {
            let mut utf16 = 0u32;
            for (offset, line_char) in source[line_byte_start..].char_indices() {
                if line_char == '\n' {
                    return line_byte_start + offset;
                }
                let width = line_char.len_utf16() as u32;
                if utf16 + width > pos.character {
                    return line_byte_start + offset;
                }
                utf16 += width;
                if utf16 == pos.character {
                    return line_byte_start + offset + line_char.len_utf8();
                }
            }
            return source.len();
        }
        if ch == '\n' {
            current_line += 1;
            line_byte_start = i + 1;
        }
    }

    if current_line == pos.line {
        return source.len();
    }

    source.len()
}

/// Convert a UTF-8 byte offset into an LSP [`Position`] (0-based line and
/// UTF-16 code-unit column).
pub fn offset_to_position(source: &str, offset: usize) -> Position {
    let offset = offset.min(source.len());
    let mut line = 0u32;
    let mut character = 0u32;

    for (index, ch) in source.char_indices() {
        let end = index + ch.len_utf8();
        if end > offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            character = 0;
        } else {
            character += ch.len_utf16() as u32;
        }
    }

    Position::new(line, character)
}

/// Byte offsets of each line start, for repeated [`offset_to_position`]
/// conversions over one document without rescanning it from the start.
pub struct LineIndex<'a> {
    source: &'a str,
    line_starts: Vec<usize>,
}

impl<'a> LineIndex<'a> {
    pub fn new(source: &'a str) -> Self {
        let line_starts = std::iter::once(0)
            .chain(source.match_indices('\n').map(|(index, _)| index + 1))
            .collect();
        Self {
            source,
            line_starts,
        }
    }

    /// Same result as [`offset_to_position`], in time proportional to the
    /// length of the offset's line.
    pub fn position(&self, offset: usize) -> Position {
        let mut offset = offset.min(self.source.len());
        while !self.source.is_char_boundary(offset) {
            offset -= 1;
        }
        let line = self.line_starts.partition_point(|start| *start <= offset) - 1;
        let character = self.source[self.line_starts[line]..offset]
            .chars()
            .map(|ch| ch.len_utf16() as u32)
            .sum();
        Position::new(line as u32, character)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_index_matches_offset_to_position_at_every_byte() {
        let source = "a\né😀b\n\n\tz€\nlast";
        let index = LineIndex::new(source);
        for offset in 0..=source.len() + 2 {
            assert_eq!(
                index.position(offset),
                offset_to_position(source, offset),
                "offset {offset}"
            );
        }
    }

    #[test]
    fn converts_utf16_positions_to_utf8_offsets() {
        let source = "é😀x\nnext";

        assert_eq!(position_to_offset(source, Position::new(0, 0)), 0);
        assert_eq!(position_to_offset(source, Position::new(0, 1)), 2);
        assert_eq!(position_to_offset(source, Position::new(0, 3)), 6);
        assert_eq!(position_to_offset(source, Position::new(0, 4)), 7);
        assert_eq!(position_to_offset(source, Position::new(1, 0)), 8);
    }

    #[test]
    fn converts_utf8_offsets_to_utf16_positions() {
        let source = "é😀x\nnext";

        assert_eq!(offset_to_position(source, 0), Position::new(0, 0));
        assert_eq!(offset_to_position(source, 2), Position::new(0, 1));
        assert_eq!(offset_to_position(source, 6), Position::new(0, 3));
        assert_eq!(offset_to_position(source, 7), Position::new(0, 4));
        assert_eq!(offset_to_position(source, 8), Position::new(1, 0));
    }

    #[test]
    fn rounds_offsets_inside_a_utf8_codepoint_back_to_its_start() {
        assert_eq!(offset_to_position("é", 1), Position::new(0, 0));
    }

    #[test]
    fn template_context_follows_the_tag_the_cursor_is_in() {
        let context = |source: &str| template_context_at(source, source.len());

        for source in [
            "<box class=\"a\" ",
            "<box class='a' on",
            "<box visible={a < b} ",
            "<box title=\"a > b\" ",
            "<box title={t(\"}\")} hid",
            "<box disabled ",
            "<!-- <text x=\" --><box ",
            "<text>a</text><box class=\"{x}\" ",
        ] {
            assert!(
                matches!(context(source), TemplateContext::AttrName { ref tag } if tag == "box"),
                "{source}: {:?}",
                context(source)
            );
        }
        for (source, name) in [
            ("<box class=\"a\" title=\"", "title"),
            ("<box class=\"a\" title=\"x y", "title"),
            ("<box visible={shown} class=", "class"),
            ("<box class = 'a b", "class"),
        ] {
            assert!(
                matches!(
                    context(source),
                    TemplateContext::AttrValue { ref tag, ref attr } if tag == "box" && attr == name
                ),
                "{source}: {:?}",
                context(source)
            );
        }
        for source in ["<box title={", "<box title=\"{a", "<text>{label", "<box class=\"a\" title={t(\"}\""] {
            assert!(matches!(context(source), TemplateContext::Expr), "{source}");
        }
        for source in ["<box>", "<box class=\"a\" />", "<text>a</te", "<!-- <box ", "<text>{a}"] {
            assert!(matches!(context(source), TemplateContext::Content), "{source}");
        }
        assert!(matches!(
            context("<text>🙂</text><bo"),
            TemplateContext::TagName { ref partial } if partial == "bo"
        ));
    }

    #[test]
    fn luau_tokens_retain_an_incomplete_member_path() {
        let tokens = significant_lua_tokens("mesh.locale.");
        assert_eq!(
            trailing_lua_path(&tokens, "mesh.locale.".len()).as_deref(),
            Some("mesh.locale.")
        );
        assert!(matches!(
            script_context_at("mesh.locale.", "mesh.locale.".len()),
            ScriptContext::MeshApi { prefix } if prefix == "locale."
        ));
    }

    #[test]
    fn script_context_handles_a_script_block_prefix() {
        assert!(matches!(
            script_context_at("\nmesh.locale.", "\nmesh.locale.".len()),
            ScriptContext::MeshApi { prefix } if prefix == "locale."
        ));
    }

    #[test]
    fn luau_context_ignores_comments_and_string_contents() {
        let source = "-- refs.fake.\nlocal text = \"mesh.fake.\"\nrefs.real.";
        assert!(matches!(
            script_context_at(source, source.len()),
            ScriptContext::RefMember { ref_name, prefix }
                if ref_name == "real" && prefix.is_empty()
        ));

        let source = "local text = \"refs.fake.\"";
        assert!(matches!(
            script_context_at(source, source.len()),
            ScriptContext::General
        ));
    }
}

/// Determine which top-level block the cursor byte offset falls in.
pub fn block_at_offset(doc: &Document, offset: usize) -> BlockLocation<'_> {
    if doc.is_provider() {
        return BlockLocation {
            block: Block::Script,
            content: &doc.source,
            offset_in_block: offset,
        };
    }

    const BLOCKS: &[(&str, Block)] = &[
        ("template", Block::Template),
        ("script", Block::Script),
        ("style", Block::Style),
        ("i18n", Block::I18n),
    ];

    for (name, kind) in BLOCKS {
        if let Some(span) = doc.block_content_span(name)
            && (span.start..=span.end).contains(&offset)
        {
            return BlockLocation {
                block: kind.clone(),
                content: &doc.source[span.start..span.end],
                offset_in_block: offset - span.start,
            };
        }
    }

    BlockLocation {
        block: Block::TopLevel,
        content: &doc.source,
        offset_in_block: offset,
    }
}

/// Classify the cursor position within a template block.
///
/// The block is read forward from its start, because a `<`, `>`, `=` or quote
/// inside an attribute value, an expression or a comment says nothing about
/// the tag the cursor is in.
pub fn template_context_at(block_content: &str, offset: usize) -> TemplateContext {
    let before = &block_content[..offset.min(block_content.len())];
    let bytes = before.as_bytes();
    let mut cursor = 0;

    while cursor < bytes.len() {
        let literal = [("<!--", "-->"), ("<![CDATA[", "]]>")]
            .into_iter()
            .find(|(open, _)| bytes[cursor..].starts_with(open.as_bytes()));
        if let Some((open, close)) = literal {
            match before[cursor + open.len()..].find(close) {
                Some(end) => cursor += open.len() + end + close.len(),
                None => return TemplateContext::Content,
            }
            continue;
        }
        match bytes[cursor] {
            b'{' => match skip_template_braces(before, cursor) {
                Some(end) => cursor = end,
                None => return TemplateContext::Expr,
            },
            b'<' => match skip_template_tag(before, cursor) {
                Ok(end) => cursor = end,
                Err(context) => return context,
            },
            _ => cursor += 1,
        }
    }

    TemplateContext::Content
}

/// The offset after the tag opened at `open`, or the context of a cursor at
/// the end of `before` when the tag is still being typed there.
fn skip_template_tag(before: &str, open: usize) -> Result<usize, TemplateContext> {
    let bytes = before.as_bytes();
    let skip_whitespace = |mut cursor: usize| {
        while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
            cursor += 1;
        }
        cursor
    };
    let mut cursor = open + 1;
    if bytes.get(cursor) == Some(&b'/') {
        return before[cursor..]
            .find('>')
            .map(|end| cursor + end + 1)
            .ok_or(TemplateContext::Content);
    }

    let name_start = cursor;
    while bytes
        .get(cursor)
        .is_some_and(|byte| !byte.is_ascii_whitespace() && !matches!(byte, b'>' | b'/'))
    {
        cursor += 1;
    }
    let tag = &before[name_start..cursor];
    if cursor == bytes.len() {
        return Err(TemplateContext::TagName {
            partial: tag.to_string(),
        });
    }

    loop {
        cursor = skip_whitespace(cursor);
        let attr_start = cursor;
        match bytes.get(cursor) {
            None => break,
            Some(b'>') => return Ok(cursor + 1),
            Some(b'/') => {
                cursor += 1;
                continue;
            }
            Some(b'{') => match skip_template_braces(before, cursor) {
                Some(end) => {
                    cursor = end;
                    continue;
                }
                None => return Err(TemplateContext::Expr),
            },
            Some(_) => {}
        }
        while bytes.get(cursor).is_some_and(|byte| {
            !byte.is_ascii_whitespace() && !matches!(byte, b'=' | b'>' | b'/' | b'{')
        }) {
            cursor += 1;
        }
        if cursor == bytes.len() {
            break;
        }
        let attr = &before[attr_start..cursor];
        let value_context = || TemplateContext::AttrValue {
            tag: tag.to_string(),
            attr: attr.to_string(),
        };
        let after_name = skip_whitespace(cursor);
        if bytes.get(after_name) != Some(&b'=') {
            continue;
        }
        let mut value = skip_whitespace(after_name + 1);
        match bytes.get(value) {
            None => return Err(value_context()),
            Some(&quote) if matches!(quote, b'"' | b'\'') => {
                value += 1;
                loop {
                    match bytes.get(value) {
                        None => return Err(value_context()),
                        Some(byte) if *byte == quote => break,
                        Some(b'{') => match skip_template_braces(before, value) {
                            Some(end) => value = end,
                            None => return Err(TemplateContext::Expr),
                        },
                        Some(_) => value += 1,
                    }
                }
                cursor = value + 1;
            }
            Some(b'{') => match skip_template_braces(before, value) {
                Some(end) => cursor = end,
                None => return Err(TemplateContext::Expr),
            },
            Some(_) => {
                while bytes
                    .get(value)
                    .is_some_and(|byte| !byte.is_ascii_whitespace() && *byte != b'>')
                {
                    value += 1;
                }
                if value == bytes.len() {
                    return Err(value_context());
                }
                cursor = value;
            }
        }
    }

    Err(TemplateContext::AttrName {
        tag: tag.to_string(),
    })
}

/// The offset after the `}` matching the `{` at `open`, skipping braces in
/// Luau short strings. `None` when the expression is still open.
fn skip_template_braces(source: &str, open: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut depth = 0usize;
    let mut quote = None;
    let mut cursor = open;
    while let Some(&byte) = bytes.get(cursor) {
        cursor += 1;
        match quote {
            Some(_) if byte == b'\\' => cursor += 1,
            Some(active) if byte == active => quote = None,
            Some(_) => {}
            None => match byte {
                b'"' | b'\'' => quote = Some(byte),
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(cursor);
                    }
                }
                _ => {}
            },
        }
    }
    None
}

/// Classify the cursor position within a style block.
pub fn style_context_at(block_content: &str, offset: usize) -> StyleContext {
    let before = &block_content[..offset.min(block_content.len())];

    let last_open = before.rfind('{');
    let last_close = before.rfind('}');

    let Some(open) = last_open else {
        return selector_context(before);
    };

    if let Some(close) = last_close.filter(|close| *close > open) {
        return selector_context(&before[close + 1..]);
    }

    // Inside a declaration block
    let inside = &before[open + 1..];

    // `@container` and `@context` blocks hold rules, so what follows their
    // brace is a selector or another at-rule, not a declaration.
    let header_start = before[..open]
        .rfind(|ch| matches!(ch, '{' | '}' | ';'))
        .map_or(0, |index| index + 1);
    let header = before[header_start..open].trim_start();
    if header.starts_with("@container") || header.starts_with("@context") {
        return style_context_at(inside, inside.len());
    }

    // Find the last complete declaration (ends with ';')
    let last_semi = inside.rfind(';');
    let after_last_semi = last_semi.map(|s| &inside[s + 1..]).unwrap_or(inside);
    let current_decl = after_last_semi.trim_start();

    if let Some(colon_pos) = current_decl.rfind(':') {
        let property = current_decl[..colon_pos].trim().to_string();
        let value_before_cursor = &current_decl[colon_pos + 1..];
        if let Some(var_start) = value_before_cursor.rfind("var(") {
            let after_var = &value_before_cursor[var_start + "var(".len()..];
            if !after_var.contains(')') {
                return StyleContext::Variable {
                    prefix: after_var.trim().to_string(),
                };
            }
        }
        if let Some(prop_start) = value_before_cursor.rfind("prop(") {
            let after_prop = &value_before_cursor[prop_start + "prop(".len()..];
            if !after_prop.contains(')') {
                return StyleContext::Prop {
                    prefix: after_prop.trim().to_string(),
                };
            }
        }
        StyleContext::Value { property }
    } else {
        StyleContext::Property
    }
}

/// A selector being typed: after `::` it completes a control part.
fn selector_context(selector: &str) -> StyleContext {
    let selector = selector.trim_start();
    if let Some(at_rule) = selector.strip_prefix('@') {
        let name_end = at_rule
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-'))
            .unwrap_or(at_rule.len());
        let (name, prelude) = at_rule.split_at(name_end);
        if prelude.is_empty() {
            return StyleContext::AtRule {
                prefix: name.to_string(),
            };
        }
        // The innermost unclosed parenthesis is the term being typed.
        if let Some(open) = prelude.rfind('(')
            && !prelude[open..].contains(')')
        {
            let term = &prelude[open + 1..];
            return StyleContext::AtRulePrelude {
                rule: name.to_ascii_lowercase(),
                key: term
                    .split_once(':')
                    .map(|(key, _)| key.trim().to_string()),
            };
        }
        return StyleContext::Selector;
    }
    let typed_name = selector
        .trim_end_matches(|ch: char| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
    let Some(host) = typed_name.strip_suffix("::") else {
        return StyleContext::Selector;
    };
    let tag: String = host
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
        .collect();
    StyleContext::Part {
        host: (!tag.is_empty()).then_some(tag),
    }
}

/// Classify the cursor position within a script block.
pub fn script_context_at(block_content: &str, offset: usize) -> ScriptContext {
    let before = &block_content[..offset.min(block_content.len())];
    let tokens = significant_lua_tokens(before);

    if let [prior @ .., keyword, name] = tokens.as_slice()
        && is_symbol(keyword, Symbol::Function)
        && !prior.last().is_some_and(|t| is_symbol(t, Symbol::Local))
        && name.end == before.len()
        && let Some(prefix) = identifier(name)
    {
        return ScriptContext::FunctionName { prefix: prefix.to_string() };
    }
    if let [prior @ .., keyword] = tokens.as_slice()
        && is_symbol(keyword, Symbol::Function)
        && !prior.last().is_some_and(|t| is_symbol(t, Symbol::Local))
        && keyword.end < before.len()
        && before[keyword.end..].trim().is_empty()
    {
        return ScriptContext::FunctionName { prefix: String::new() };
    }

    // Cursor inside a `require(...)` / `import(...)` string argument: the first
    // argument completes module specifiers; later `import` arguments complete the
    // named members of the already-typed specifier.
    if let Some(cursor) = import_cursor(&tokens, before.len()) {
        if cursor.arg_string_index == 0 {
            return ScriptContext::ImportSpecifier {
                prefix: cursor.prefix,
            };
        }
        if cursor.callee == "import" {
            if let Some(specifier) = cursor.first_arg {
                return ScriptContext::ImportMember {
                    specifier,
                    prefix: cursor.prefix,
                };
            }
        }
        // `require` takes a single argument; nothing to complete past it.
        return ScriptContext::General;
    }

    // Service names are string arguments, so identify the call from parsed
    // tokens rather than looking for a textual `mesh.service.*("` suffix.
    if let Some(cursor) = service_cursor(&tokens, before.len()) {
        if cursor.arg_string_index == 0 {
            return ScriptContext::ServiceName;
        }
    }

    // Check for member contexts from the Luau token path.
    if let Some(path) = trailing_lua_path(&tokens, before.len()) {
        if let Some(prefix) = path.strip_prefix("event.current_target.") {
            return ScriptContext::EventCurrentTarget {
                prefix: prefix.to_string(),
            };
        }
        if let Some(rest) = path.strip_prefix("refs.") {
            if let Some((separator, _)) = rest
                .char_indices()
                .find(|(_, character)| matches!(character, '.' | ':'))
            {
                let (ref_name, prefix) = rest.split_at(separator);
                let prefix = prefix.trim_start_matches(['.', ':']);
                return ScriptContext::RefMember {
                    ref_name: ref_name.to_string(),
                    prefix: prefix.to_string(),
                };
            }
            return ScriptContext::Refs {
                prefix: rest.to_string(),
            };
        }
        if let Some(prefix) = path.strip_prefix("props.") {
            return ScriptContext::Props {
                prefix: prefix.to_string(),
            };
        }
        if path.starts_with("task.") || path.starts_with("module.") {
            return ScriptContext::ScriptLibrary { path };
        }
        if let Some(prefix) = path.strip_prefix("mesh.") {
            return ScriptContext::MeshApi {
                prefix: prefix.to_string(),
            };
        }
    }

    ScriptContext::General
}

#[derive(Debug, Clone)]
struct LuaToken {
    kind: TokenType,
    start: usize,
    end: usize,
    recovered: bool,
}

fn significant_lua_tokens(source: &str) -> Vec<LuaToken> {
    let mut lexer = Lexer::new(source, LuaVersion::new());
    let mut tokens = Vec::new();

    while let Some(result) = lexer.consume() {
        let (reference, recovered) = match result {
            LexerResult::Ok(reference) => (reference, false),
            LexerResult::Recovered(reference, _) => (reference, true),
            LexerResult::Fatal(_) => break,
        };
        let token = reference.token();
        if matches!(token.token_type(), TokenType::Eof) {
            break;
        }
        if token.token_type().is_trivia() {
            continue;
        }
        tokens.push(LuaToken {
            kind: token.token_type().clone(),
            start: token.start_position().bytes(),
            end: token.end_position().bytes(),
            recovered,
        });
    }

    tokens
}

fn is_symbol(token: &LuaToken, symbol: Symbol) -> bool {
    matches!(
        &token.kind,
        TokenType::Symbol { symbol: actual } if *actual == symbol
    )
}

fn identifier(token: &LuaToken) -> Option<&str> {
    match &token.kind {
        TokenType::Identifier { identifier } => Some(identifier.as_str()),
        _ => None,
    }
}

fn string_literal(token: &LuaToken) -> Option<&str> {
    match &token.kind {
        TokenType::StringLiteral { literal, .. } => Some(literal.as_str()),
        _ => None,
    }
}

/// Return the contiguous member path ending at `end`, where `end` is an
/// exclusive token index. Every part is supplied by the Luau lexer, so the
/// result cannot be sourced from a comment or another string literal.
fn lua_path_before(tokens: &[LuaToken], end: usize) -> Option<String> {
    let mut start = end;
    while start > 0 {
        let token = &tokens[start - 1];
        if identifier(token).is_some()
            || is_symbol(token, Symbol::Dot)
            || is_symbol(token, Symbol::Colon)
        {
            start -= 1;
        } else {
            break;
        }
    }
    if start == end || identifier(&tokens[start]).is_none() {
        return None;
    }

    let mut path = String::new();
    for token in &tokens[start..end] {
        if let Some(name) = identifier(token) {
            path.push_str(name);
        } else if is_symbol(token, Symbol::Dot) {
            path.push('.');
        } else if is_symbol(token, Symbol::Colon) {
            path.push(':');
        } else {
            return None;
        }
    }
    Some(path)
}

fn trailing_lua_path(tokens: &[LuaToken], source_len: usize) -> Option<String> {
    if tokens.last()?.end != source_len {
        return None;
    }
    let path = lua_path_before(tokens, tokens.len())?;
    path.contains('.').then_some(path)
}

struct CallCursor {
    callee: String,
    arg_string_index: usize,
    prefix: String,
    first_arg: Option<String>,
}

fn open_call_cursor(tokens: &[LuaToken], source_len: usize) -> Option<CallCursor> {
    let current = tokens.last()?;
    if current.start >= current.end || current.end != source_len {
        return None;
    }
    let prefix = string_literal(current)?.to_string();
    if !current.recovered {
        return None;
    }

    for open in (0..tokens.len().saturating_sub(1)).rev() {
        if !is_symbol(&tokens[open], Symbol::LeftParen) {
            continue;
        }
        let Some(callee) = lua_path_before(tokens, open) else {
            continue;
        };
        let mut depth = 1usize;
        let mut arg_string_index = 0usize;
        let mut first_arg = None;
        let mut current_is_top_level = false;

        for (index, token) in tokens.iter().enumerate().skip(open + 1) {
            if is_symbol(token, Symbol::LeftParen) {
                depth += 1;
                continue;
            }
            if is_symbol(token, Symbol::RightParen) {
                if depth == 1 {
                    break;
                }
                depth -= 1;
                continue;
            }
            if depth != 1 {
                continue;
            }
            if is_symbol(token, Symbol::Comma) {
                arg_string_index += 1;
                continue;
            }
            if let Some(value) = string_literal(token) {
                if index == tokens.len() - 1 {
                    current_is_top_level = true;
                } else if arg_string_index == 0 && first_arg.is_none() {
                    first_arg = Some(value.to_string());
                }
            }
        }

        if current_is_top_level {
            return Some(CallCursor {
                callee,
                arg_string_index,
                prefix,
                first_arg,
            });
        }
    }

    None
}

fn import_cursor(tokens: &[LuaToken], source_len: usize) -> Option<CallCursor> {
    let cursor = open_call_cursor(tokens, source_len)?;
    matches!(cursor.callee.as_str(), "require" | "import").then_some(cursor)
}

fn service_cursor(tokens: &[LuaToken], source_len: usize) -> Option<CallCursor> {
    let cursor = open_call_cursor(tokens, source_len)?;
    matches!(
        cursor.callee.as_str(),
        "mesh.service.bind" | "mesh.service.on"
    )
    .then_some(cursor)
}
