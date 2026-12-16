use std::collections::HashSet;

use mesh_core_component::ComponentImportTarget;
use tower_lsp::lsp_types::{
    SemanticToken, SemanticTokenModifier, SemanticTokenType, SemanticTokens,
    SemanticTokensFullOptions, SemanticTokensLegend, SemanticTokensOptions, SemanticTokensResult,
    SemanticTokensServerCapabilities, WorkDoneProgressOptions,
};

use crate::{document::Document, knowledge::tags::TAG_DEFS};

const TOKEN_MESH_BUILTIN_ELEMENT: u32 = 0;
const TOKEN_MESH_COMPONENT_ELEMENT: u32 = 1;
const TOKEN_KEYWORD: u32 = 2;
const TOKEN_VARIABLE: u32 = 3;
const TOKEN_FUNCTION: u32 = 4;
const TOKEN_STRING: u32 = 5;
const TOKEN_NUMBER: u32 = 6;
const TOKEN_OPERATOR: u32 = 7;
const TOKEN_PROPERTY: u32 = 8;

pub fn server_capabilities() -> SemanticTokensServerCapabilities {
    SemanticTokensOptions {
        work_done_progress_options: WorkDoneProgressOptions::default(),
        legend: SemanticTokensLegend {
            token_types: vec![
                SemanticTokenType::new("meshBuiltinElement"),
                SemanticTokenType::new("meshComponentElement"),
                SemanticTokenType::KEYWORD,
                SemanticTokenType::VARIABLE,
                SemanticTokenType::FUNCTION,
                SemanticTokenType::STRING,
                SemanticTokenType::NUMBER,
                SemanticTokenType::OPERATOR,
                SemanticTokenType::PROPERTY,
            ],
            token_modifiers: vec![SemanticTokenModifier::DEFAULT_LIBRARY],
        },
        range: Some(false),
        full: Some(SemanticTokensFullOptions::Bool(true)),
    }
    .into()
}

pub fn full(doc: &Document) -> SemanticTokensResult {
    let mut builder = TokenBuilder::new(&doc.source);
    tokenize_top_level_block_tags(doc, &mut builder);
    tokenize_template(doc, &mut builder);
    tokenize_props(doc, &mut builder);

    SemanticTokens {
        result_id: None,
        data: builder.finish(),
    }
    .into()
}

fn tokenize_top_level_block_tags(doc: &Document, builder: &mut TokenBuilder<'_>) {
    let Some(component) = &doc.parsed else {
        return;
    };
    for block in &component.blocks {
        builder.push(block.open_tag.start + 1, block.name.len(), TOKEN_KEYWORD, 0);
        if block.close_tag.len() != 0 {
            builder.push(
                block.close_tag.start + 2,
                block.name.len(),
                TOKEN_KEYWORD,
                0,
            );
        }
    }
}

fn tokenize_props(doc: &Document, builder: &mut TokenBuilder<'_>) {
    use full_moon::{
        LuaVersion,
        tokenizer::{Lexer, LexerResult, TokenType},
    };
    let Some(span) = doc.block_content_span("props") else {
        return;
    };
    let start = span.start;
    let source = &doc.source[start..span.end];
    let mut lexer = Lexer::new(source, LuaVersion::new());
    while let Some(result) = lexer.consume() {
        let token = match result {
            LexerResult::Ok(token) | LexerResult::Recovered(token, _) => token,
            LexerResult::Fatal(_) => break,
        };
        let offset = token.start_position().bytes();
        let end = token.end_position().bytes();
        let kind = match token.token_type() {
            TokenType::Identifier { .. } => {
                let next = source[end..].trim_start();
                if next.starts_with('=') {
                    TOKEN_PROPERTY
                } else if next.starts_with('(') {
                    TOKEN_FUNCTION
                } else {
                    TOKEN_VARIABLE
                }
            }
            TokenType::Number { .. } => TOKEN_NUMBER,
            TokenType::StringLiteral { .. } => TOKEN_STRING,
            TokenType::Symbol { .. } => {
                if token
                    .token()
                    .to_string()
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_alphabetic())
                {
                    TOKEN_KEYWORD
                } else {
                    TOKEN_OPERATOR
                }
            }
            _ => continue,
        };
        let mut position = offset;
        for line in source[offset..end].split_inclusive('\n') {
            let content = line.trim_end_matches(['\r', '\n']);
            builder.push(start + position, content.len(), kind, 0);
            position += line.len();
        }
    }
}

fn tokenize_template(doc: &Document, builder: &mut TokenBuilder<'_>) {
    let Some(span) = doc.block_content_span("template") else {
        return;
    };
    let template_start = span.start;

    let builtin_tags: HashSet<&'static str> = TAG_DEFS.iter().map(|tag| tag.name).collect();
    let imported_components: HashSet<&str> = doc
        .imports
        .iter()
        .filter(|import| {
            matches!(
                import.target,
                ComponentImportTarget::ComponentLocal(_)
                    | ComponentImportTarget::ComponentModule(_)
                    | ComponentImportTarget::ModulePath { .. }
            )
        })
        .map(|import| import.alias.as_str())
        .collect();

    let template = &doc.source[template_start..span.end];
    let bytes = template.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        match bytes[i] {
            b'<' => {
                if template[i..].starts_with("<!--") {
                    i += template[i + 4..]
                        .find("-->")
                        .map(|end| end + 7)
                        .unwrap_or(bytes.len() - i);
                    continue;
                }
                i = tokenize_tag(
                    template,
                    i,
                    template_start,
                    &builtin_tags,
                    &imported_components,
                    builder,
                );
            }
            b'{' => {
                i = tokenize_brace_expr(template, i, template_start, builder);
            }
            _ => i += 1,
        }
    }
}

fn tokenize_tag(
    template: &str,
    lt: usize,
    base_offset: usize,
    builtin_tags: &HashSet<&'static str>,
    imported_components: &HashSet<&str>,
    builder: &mut TokenBuilder<'_>,
) -> usize {
    let bytes = template.as_bytes();
    let mut i = lt + 1;
    if i < bytes.len() && bytes[i] == b'/' {
        i += 1;
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }

    let tag_start = i;
    while i < bytes.len() && is_tag_name_byte(bytes[i]) {
        i += 1;
    }
    let tag = &template[tag_start..i];
    if !tag.is_empty() {
        if builtin_tags.contains(tag) {
            builder.push(
                base_offset + tag_start,
                tag.len(),
                TOKEN_MESH_BUILTIN_ELEMENT,
                1,
            );
        } else if imported_components.contains(tag) {
            builder.push(
                base_offset + tag_start,
                tag.len(),
                TOKEN_MESH_COMPONENT_ELEMENT,
                0,
            );
        } else if tag.chars().next().is_some_and(|ch| ch.is_ascii_uppercase()) {
            builder.push(
                base_offset + tag_start,
                tag.len(),
                TOKEN_MESH_COMPONENT_ELEMENT,
                0,
            );
        }
    }

    tokenize_attrs_until_tag_end(template, i, base_offset, builder)
}

fn tokenize_attrs_until_tag_end(
    template: &str,
    mut i: usize,
    base_offset: usize,
    builder: &mut TokenBuilder<'_>,
) -> usize {
    let bytes = template.as_bytes();
    let mut quote: Option<u8> = None;

    while i < bytes.len() {
        if let Some(q) = quote {
            if bytes[i] == q {
                quote = None;
                i += 1;
                continue;
            }
            if bytes[i] == b'{' {
                i = tokenize_brace_expr(template, i, base_offset, builder);
            } else {
                i += 1;
            }
            continue;
        }

        match bytes[i] {
            b'\'' | b'"' => {
                quote = Some(bytes[i]);
                i += 1;
            }
            b'>' => return i + 1,
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'>' => return i + 2,
            b'{' => i = tokenize_brace_expr(template, i, base_offset, builder),
            b if is_attr_name_start_byte(b) => {
                let attr_start = i;
                i += 1;
                while i < bytes.len() && is_attr_name_byte(bytes[i]) {
                    i += 1;
                }
                builder.push(base_offset + attr_start, i - attr_start, TOKEN_PROPERTY, 0);
            }
            _ => i += 1,
        }
    }

    i
}

fn tokenize_brace_expr(
    template: &str,
    open: usize,
    base_offset: usize,
    builder: &mut TokenBuilder<'_>,
) -> usize {
    let Some(close) = find_matching_brace(template, open) else {
        builder.push(base_offset + open, 1, TOKEN_OPERATOR, 0);
        return open + 1;
    };

    builder.push(base_offset + open, 1, TOKEN_OPERATOR, 0);
    builder.push(base_offset + close, 1, TOKEN_OPERATOR, 0);

    let mut expr_start = open + 1;
    if matches!(
        template.as_bytes().get(expr_start),
        Some(b'#' | b'/' | b':')
    ) {
        builder.push(base_offset + expr_start, 1, TOKEN_OPERATOR, 0);
        expr_start += 1;
    }
    tokenize_lua_like_expr(
        &template[expr_start..close],
        base_offset + expr_start,
        builder,
    );
    close + 1
}

fn tokenize_lua_like_expr(expr: &str, base_offset: usize, builder: &mut TokenBuilder<'_>) {
    let bytes = expr.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        match bytes[i] {
            b'\'' | b'"' => {
                let start = i;
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(bytes.len());
                    } else if bytes[i] == quote {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
                builder.push(base_offset + start, i - start, TOKEN_STRING, 0);
            }
            b'0'..=b'9' => {
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    i += 1;
                }
                builder.push(base_offset + start, i - start, TOKEN_NUMBER, 0);
            }
            b if is_lua_ident_start_byte(b) => {
                let start = i;
                i += 1;
                while i < bytes.len() && is_lua_ident_byte(bytes[i]) {
                    i += 1;
                }
                let word = &expr[start..i];
                let token_type = if is_lua_keyword(word) {
                    TOKEN_KEYWORD
                } else if next_non_ws_byte(bytes, i) == Some(b'(') {
                    TOKEN_FUNCTION
                } else {
                    TOKEN_VARIABLE
                };
                builder.push(base_offset + start, i - start, token_type, 0);
            }
            b if is_lua_operator_byte(b) => {
                builder.push(base_offset + i, 1, TOKEN_OPERATOR, 0);
                i += 1;
            }
            _ => i += 1,
        }
    }
}

fn find_matching_brace(source: &str, open: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    let mut quote: Option<u8> = None;

    while i < bytes.len() {
        if let Some(q) = quote {
            if bytes[i] == b'\\' {
                i = (i + 2).min(bytes.len());
                continue;
            }
            if bytes[i] == q {
                quote = None;
            }
            i += 1;
            continue;
        }

        match bytes[i] {
            b'\'' | b'"' => {
                quote = Some(bytes[i]);
                i += 1;
            }
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }

    None
}

fn next_non_ws_byte(bytes: &[u8], mut i: usize) -> Option<u8> {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    bytes.get(i).copied()
}

fn is_lua_keyword(word: &str) -> bool {
    matches!(
        word,
        "and"
            | "break"
            | "do"
            | "else"
            | "elseif"
            | "end"
            | "false"
            | "for"
            | "function"
            | "if"
            | "in"
            | "local"
            | "nil"
            | "not"
            | "or"
            | "repeat"
            | "return"
            | "then"
            | "true"
            | "until"
            | "while"
    )
}

fn is_lua_operator_byte(b: u8) -> bool {
    matches!(
        b,
        b'+' | b'-'
            | b'*'
            | b'/'
            | b'%'
            | b'^'
            | b'#'
            | b'='
            | b'<'
            | b'>'
            | b'~'
            | b'('
            | b')'
            | b'['
            | b']'
            | b'{'
            | b'}'
            | b'.'
            | b','
            | b':'
    )
}

fn is_tag_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':')
}

fn is_attr_name_start_byte(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b':'
}

fn is_attr_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.')
}

fn is_lua_ident_start_byte(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_lua_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[derive(Debug, Clone, Copy)]
struct AbsoluteToken {
    line: u32,
    start: u32,
    length: u32,
    token_type: u32,
    token_modifiers_bitset: u32,
}

struct TokenBuilder<'a> {
    source: &'a str,
    lines: crate::util::LineIndex<'a>,
    tokens: Vec<AbsoluteToken>,
}

impl<'a> TokenBuilder<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            lines: crate::util::LineIndex::new(source),
            tokens: Vec::new(),
        }
    }

    fn push(&mut self, offset: usize, length: usize, token_type: u32, modifiers: u32) {
        if length == 0 || offset >= self.source.len() {
            return;
        }
        let Some((line, start)) = self.line_and_character(offset) else {
            return;
        };
        let Some(token_source) = self.source.get(offset..offset.saturating_add(length)) else {
            return;
        };
        let token_length = token_source.chars().map(|ch| ch.len_utf16() as u32).sum();
        if token_length == 0 {
            return;
        }
        self.tokens.push(AbsoluteToken {
            line,
            start,
            length: token_length,
            token_type,
            token_modifiers_bitset: modifiers,
        });
    }

    fn finish(mut self) -> Vec<SemanticToken> {
        self.tokens.sort_by_key(|token| (token.line, token.start));
        self.tokens
            .into_iter()
            .scan((0, 0), |last, token| {
                let delta_line = token.line - last.0;
                let delta_start = if delta_line == 0 {
                    token.start - last.1
                } else {
                    token.start
                };
                *last = (token.line, token.start);
                Some(SemanticToken {
                    delta_line,
                    delta_start,
                    length: token.length,
                    token_type: token.token_type,
                    token_modifiers_bitset: token.token_modifiers_bitset,
                })
            })
            .collect()
    }

    fn line_and_character(&self, offset: usize) -> Option<(u32, u32)> {
        let position = self.lines.position(offset);
        Some((position.line, position.character))
    }
}

#[cfg(test)]
mod tests {
    use tower_lsp::lsp_types::SemanticTokensResult;

    use super::*;

    // cargo test -p mesh-tools-lsp --release -- semantic_tokens_release_benchmark --ignored --nocapture
    #[test]
    #[ignore]
    fn semantic_tokens_release_benchmark() {
        for rows in [250usize, 1_000, 4_000] {
            let body = (0..rows)
                .map(|row| format!("    <box class=\"row-{row}\" visible=\"{{shown}}\"><text>{{label}}</text></box>\n"))
                .collect::<String>();
            let source = format!("<script>\nlocal shown = true\nlocal label = \"x\"\n</script>\n<template>\n{body}</template>\n");
            let doc = Document::new(
                tower_lsp::lsp_types::Url::parse("file:///bench.mesh").unwrap(),
                source.clone(),
            );
            let mut samples = (0..5)
                .map(|_| {
                    let started = std::time::Instant::now();
                    std::hint::black_box(full(&doc));
                    started.elapsed().as_secs_f64() * 1e3
                })
                .collect::<Vec<_>>();
            samples.sort_by(f64::total_cmp);
            eprintln!(
                "rows={rows} bytes={} min={:.2}ms max={:.2}ms",
                source.len(),
                samples[0],
                samples[4]
            );
        }
    }

    #[test]
    fn props_semantic_tokens_use_luau_tokens_and_skip_comments() {
        let source = r#"<props>
{ -- ignored_name = fake()
    width = { type = "size", default = "10px", label = t("width") },
}
</props>
<template><box /></template>"#;
        let doc = Document::new(
            tower_lsp::lsp_types::Url::parse("file:///props.mesh").unwrap(),
            source.into(),
        );
        let SemanticTokensResult::Tokens(tokens) = full(&doc) else {
            panic!("expected tokens")
        };
        let absolute = absolute_tokens(&tokens.data);
        assert_token(source, &absolute, "props", TOKEN_KEYWORD, 0);
        assert_token(source, &absolute, "width", TOKEN_PROPERTY, 0);
        let function =
            crate::util::offset_to_position(source, source.find("t(\"width\")").unwrap());
        assert!(absolute.iter().any(|token| token.line == function.line
            && token.start == function.character
            && token.length == 1
            && token.token_type == TOKEN_FUNCTION));
        let ignored = source.find("ignored_name").unwrap();
        let position = crate::util::offset_to_position(source, ignored);
        assert!(
            !absolute
                .iter()
                .any(|token| token.line == position.line && token.start == position.character)
        );
    }

    #[test]
    fn top_level_semantic_tokens_ignore_example_block_tags() {
        let source = r#"<template>
<!-- <style></style> -->
<box />
</template>
<script>local example = "<props></props>"</script>
<style>box { color: red }</style>"#;
        let doc = Document::new(
            tower_lsp::lsp_types::Url::parse("file:///test.mesh").unwrap(),
            source.into(),
        );
        let SemanticTokensResult::Tokens(tokens) = full(&doc) else {
            panic!("expected tokens")
        };
        let keywords: Vec<_> = absolute_tokens(&tokens.data)
            .into_iter()
            .filter(|token| token.token_type == TOKEN_KEYWORD)
            .map(|token| token.line)
            .collect();
        assert_eq!(keywords, [0, 3, 4, 4, 5, 5]);
    }

    #[test]
    fn template_semantic_tokens_distinguish_elements_and_lua_insertions() {
        let source = r#"<template>
  <row title={if count > 0 then "ready" else "empty"}>
    <StatusPill value={format_count(count)} />
  </row>
</template>

<script lang="luau">
local StatusPill = require("./status-pill.mesh")
</script>
"#;
        let doc = Document::new(
            tower_lsp::lsp_types::Url::parse("file:///test.mesh").unwrap(),
            source.to_string(),
        );

        let SemanticTokensResult::Tokens(tokens) = full(&doc) else {
            panic!("expected full semantic tokens");
        };
        let absolute = absolute_tokens(&tokens.data);

        assert_token(source, &absolute, "row", TOKEN_MESH_BUILTIN_ELEMENT, 1);
        assert_token(
            source,
            &absolute,
            "StatusPill",
            TOKEN_MESH_COMPONENT_ELEMENT,
            0,
        );
        assert_token(source, &absolute, "if", TOKEN_KEYWORD, 0);
        assert_token(source, &absolute, "count", TOKEN_VARIABLE, 0);
        assert_token(source, &absolute, "format_count", TOKEN_FUNCTION, 0);
        assert_token(source, &absolute, "\"ready\"", TOKEN_STRING, 0);
    }

    #[test]
    fn unicode_semantic_tokens_use_utf16_start_and_length() {
        let source = r#"<template>
  <text title="😀" value={ "é😀" } />
</template>
"#;
        let doc = Document::new(
            tower_lsp::lsp_types::Url::parse("file:///test.mesh").unwrap(),
            source.to_string(),
        );

        let SemanticTokensResult::Tokens(tokens) = full(&doc) else {
            panic!("expected full semantic tokens");
        };
        let absolute = absolute_tokens(&tokens.data);

        assert_token(source, &absolute, "\"é😀\"", TOKEN_STRING, 0);
    }

    fn assert_token(
        source: &str,
        tokens: &[AbsoluteToken],
        text: &str,
        token_type: u32,
        token_modifiers_bitset: u32,
    ) {
        let offset = source.find(text).expect("test fixture contains text");
        let position = crate::util::offset_to_position(source, offset);
        let length = text.chars().map(|ch| ch.len_utf16() as u32).sum::<u32>();
        assert!(
            tokens.iter().any(|token| {
                token.line == position.line
                    && token.start == position.character
                    && token.length == length
                    && token.token_type == token_type
                    && token.token_modifiers_bitset == token_modifiers_bitset
            }),
            "missing token {text:?} at {}:{} with type {token_type}",
            position.line,
            position.character
        );
    }

    fn absolute_tokens(tokens: &[SemanticToken]) -> Vec<AbsoluteToken> {
        let mut line = 0;
        let mut start = 0;
        tokens
            .iter()
            .map(|token| {
                line += token.delta_line;
                start = if token.delta_line == 0 {
                    start + token.delta_start
                } else {
                    token.delta_start
                };
                AbsoluteToken {
                    line,
                    start,
                    length: token.length,
                    token_type: token.token_type,
                    token_modifiers_bitset: token.token_modifiers_bitset,
                }
            })
            .collect()
    }
}
