//! Shared compilation for expressions embedded in `.mesh`
//! templates.
//!
//! A component is parsed once into [`CompiledExpression`] values.  The live
//! runtime registers those values as lexical Luau closures. Evaluation belongs
//! to the runtime resolver, which owns the realm and callback budgets.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::{Mutex, OnceLock, mpsc};

const PARSER_STACK_BYTES: usize = 16 * 1024 * 1024;
/// Distinct expressions retained across both cache generations. Shipped
/// modules use a few hundred; an editor session can otherwise grow without
/// bound as every keystroke compiles a new source.
const MAX_CACHED_EXPRESSIONS: usize = 4096;

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum ExpressionCompileError {
    #[error("expression is empty")]
    Empty,
    #[error("malformed Luau expression")]
    Malformed,
    #[error(
        "expression contains unsupported non-ASCII character {character:?} at byte offset {byte_offset}"
    )]
    NonAscii { character: char, byte_offset: usize },
    #[error("expression parser panicked")]
    ParserPanicked,
    #[error("could not start expression parser: {0}")]
    ParserThread(String),
}

/// The validated, cacheable semantic unit shared by every template consumer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledExpression {
    source: String,
    calls_function: bool,
    references: Vec<String>,
    is_reference: bool,
    reference_path: Option<Vec<String>>,
    style_parts: Option<Vec<StylePart>>,
}

/// One piece of a style binding built only from literal text and
/// `style:prop={path}` directives whose value is a plain reference path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StylePart {
    Literal(String),
    Declaration { property: String, path: Vec<String> },
}

pub type SharedCompiledExpression = Arc<CompiledExpression>;

/// The host helper a `style:prop={value}` directive lowers to, called as
/// `__mesh_style_declaration("prop", value)`. It returns `""` for `nil` or
/// `false` and `"prop: value; "` otherwise, so `value` is evaluated once.
/// Template evaluators bind it in every expression environment; it is pure,
/// so calling it neither reads component members nor counts as a function
/// call for dependency tracking.
pub const STYLE_DECLARATION_HELPER: &str = "__mesh_style_declaration";

impl CompiledExpression {
    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn calls_function(&self) -> bool {
        self.calls_function
    }

    pub fn referenced_identifiers(&self) -> &[String] {
        &self.references
    }
    /// A plain name or dotted field reference, derived from the parsed AST.
    /// Dynamic indexing, calls and operators have no static reference path.
    pub fn reference_path(&self) -> Option<&[String]> {
        self.reference_path.as_deref()
    }

    pub fn is_reference(&self) -> bool {
        self.is_reference
    }

    /// The pieces of a style binding concatenated from string literals and
    /// style directives over plain reference paths, which a host can evaluate
    /// without the script runtime. `None` for any other expression.
    pub fn style_parts(&self) -> Option<&[StylePart]> {
        self.style_parts.as_deref()
    }
}

#[derive(Default)]
struct ExpressionMetadata {
    calls_function: bool,
    references: HashSet<String>,
    scopes: Vec<HashSet<String>>,
    block_bindings: HashMap<usize, HashSet<String>>,
    repeat_blocks: HashSet<usize>,
}
impl ExpressionMetadata {
    fn reference(&mut self, name: String) {
        if name == STYLE_DECLARATION_HELPER {
            return;
        }
        if !self.scopes.iter().rev().any(|scope| scope.contains(&name)) {
            self.references.insert(name);
        }
    }
}
impl full_moon::visitors::Visitor for ExpressionMetadata {
    fn visit_function_call(&mut self, call: &full_moon::ast::FunctionCall) {
        let style_declaration = matches!(
            call.prefix(),
            full_moon::ast::Prefix::Name(name) if name.token().to_string() == STYLE_DECLARATION_HELPER
        ) && call.suffixes().count() == 1;
        if !style_declaration {
            self.calls_function = true;
        }
    }
    fn visit_var(&mut self, var: &full_moon::ast::Var) {
        if let full_moon::ast::Var::Name(name) = var {
            self.reference(name.token().to_string());
        }
    }
    fn visit_prefix(&mut self, prefix: &full_moon::ast::Prefix) {
        if let full_moon::ast::Prefix::Name(name) = prefix {
            self.reference(name.token().to_string());
        }
    }
    fn visit_block(&mut self, block: &full_moon::ast::Block) {
        self.scopes.push(
            self.block_bindings
                .remove(&(block as *const _ as usize))
                .unwrap_or_default(),
        );
    }
    fn visit_block_end(&mut self, block: &full_moon::ast::Block) {
        if !self.repeat_blocks.contains(&(block as *const _ as usize)) {
            self.scopes.pop();
        }
    }
    fn visit_function_body(&mut self, body: &full_moon::ast::FunctionBody) {
        let scope = self
            .block_bindings
            .entry(body.block() as *const _ as usize)
            .or_default();
        for parameter in body.parameters().iter() {
            if let full_moon::ast::Parameter::Name(name) = parameter {
                scope.insert(name.token().to_string());
            }
        }
    }
    fn visit_function_declaration(&mut self, function: &full_moon::ast::FunctionDeclaration) {
        if function.name().names().len() > 1 || function.name().method_name().is_some() {
            if let Some(name) = function.name().names().iter().next() {
                self.reference(name.token().to_string());
            }
        }
        if function.name().method_name().is_some() {
            self.block_bindings
                .entry(function.body().block() as *const _ as usize)
                .or_default()
                .insert("self".into());
        }
    }
    fn visit_local_assignment_end(&mut self, assignment: &full_moon::ast::LocalAssignment) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.extend(
                assignment
                    .names()
                    .iter()
                    .map(|name| name.token().to_string()),
            );
        }
    }
    fn visit_local_function(&mut self, function: &full_moon::ast::LocalFunction) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(function.name().token().to_string());
        }
    }
    fn visit_numeric_for(&mut self, statement: &full_moon::ast::NumericFor) {
        self.block_bindings
            .entry(statement.block() as *const _ as usize)
            .or_default()
            .insert(statement.index_variable().token().to_string());
    }
    fn visit_generic_for(&mut self, statement: &full_moon::ast::GenericFor) {
        self.block_bindings
            .entry(statement.block() as *const _ as usize)
            .or_default()
            .extend(
                statement
                    .names()
                    .iter()
                    .map(|name| name.token().to_string()),
            );
    }
    fn visit_repeat(&mut self, statement: &full_moon::ast::Repeat) {
        self.repeat_blocks
            .insert(statement.block() as *const _ as usize);
    }
    fn visit_repeat_end(&mut self, statement: &full_moon::ast::Repeat) {
        self.repeat_blocks
            .remove(&(statement.block() as *const _ as usize));
        self.scopes.pop();
    }
}
fn is_reference_expression(mut expression: &full_moon::ast::Expression) -> bool {
    while let full_moon::ast::Expression::Parentheses {
        expression: inner, ..
    } = expression
    {
        expression = inner;
    }
    matches!(expression, full_moon::ast::Expression::Var(_))
}

fn collect_style_parts(
    expression: &full_moon::ast::Expression,
    parts: &mut Vec<StylePart>,
) -> Option<()> {
    use full_moon::ast::{BinOp, Call, Expression, FunctionArgs, Prefix, Suffix};
    match expression {
        Expression::Parentheses { expression, .. } => collect_style_parts(expression, parts),
        Expression::BinaryOperator {
            lhs,
            binop: BinOp::TwoDots(_),
            rhs,
        } => {
            collect_style_parts(lhs, parts)?;
            collect_style_parts(rhs, parts)
        }
        Expression::String(token) => {
            parts.push(StylePart::Literal(plain_string_literal(token)?));
            Some(())
        }
        Expression::FunctionCall(call) => {
            let Prefix::Name(name) = call.prefix() else {
                return None;
            };
            if name.token().to_string() != STYLE_DECLARATION_HELPER {
                return None;
            }
            let mut suffixes = call.suffixes();
            let (
                Some(Suffix::Call(Call::AnonymousCall(FunctionArgs::Parentheses {
                    arguments, ..
                }))),
                None,
            ) = (suffixes.next(), suffixes.next())
            else {
                return None;
            };
            let mut arguments = arguments.iter();
            let (Some(Expression::String(property)), Some(value), None) =
                (arguments.next(), arguments.next(), arguments.next())
            else {
                return None;
            };
            parts.push(StylePart::Declaration {
                property: plain_string_literal(property)?,
                path: reference_path(value)?,
            });
            Some(())
        }
        _ => None,
    }
}

/// The text of a single-line string literal without escapes.
fn plain_string_literal(token: &full_moon::tokenizer::TokenReference) -> Option<String> {
    match token.token().token_type() {
        full_moon::tokenizer::TokenType::StringLiteral {
            literal,
            multi_line_depth: 0,
            ..
        } if !literal.contains('\\') => Some(literal.to_string()),
        _ => None,
    }
}

fn reference_path(mut expression: &full_moon::ast::Expression) -> Option<Vec<String>> {
    use full_moon::ast::{Expression, Index, Prefix, Suffix, Var};
    while let Expression::Parentheses {
        expression: inner, ..
    } = expression
    {
        expression = inner;
    }
    match expression {
        Expression::Var(Var::Name(name)) => Some(vec![name.token().to_string()]),
        Expression::Var(Var::Expression(expression)) => {
            let Prefix::Name(name) = expression.prefix() else {
                return None;
            };
            let mut path = vec![name.token().to_string()];
            for suffix in expression.suffixes() {
                let Suffix::Index(Index::Dot { name, .. }) = suffix else {
                    return None;
                };
                path.push(name.token().to_string());
            }
            Some(path)
        }
        _ => None,
    }
}

/// Two-generation bounded cache: hits in the old generation are promoted, and
/// a full young generation retires the old one, so recently used expressions
/// survive while the total stays under [`MAX_CACHED_EXPRESSIONS`].
#[derive(Default)]
struct ExpressionCache {
    young: HashMap<String, SharedCompiledExpression>,
    old: HashMap<String, SharedCompiledExpression>,
}

impl ExpressionCache {
    fn get(&mut self, source: &str) -> Option<SharedCompiledExpression> {
        if let Some(compiled) = self.young.get(source) {
            return Some(Arc::clone(compiled));
        }
        let (source, compiled) = self.old.remove_entry(source)?;
        self.insert(source, Arc::clone(&compiled));
        Some(compiled)
    }

    fn insert(&mut self, source: String, compiled: SharedCompiledExpression) {
        if self.young.len() >= MAX_CACHED_EXPRESSIONS / 2 {
            self.old = std::mem::take(&mut self.young);
        }
        self.young.insert(source, compiled);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.young.len() + self.old.len()
    }
}

static EXPRESSION_CACHE: OnceLock<Mutex<ExpressionCache>> = OnceLock::new();

fn expression_cache() -> std::sync::MutexGuard<'static, ExpressionCache> {
    EXPRESSION_CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `(calls_function, sorted references, is_reference, reference_path)`, or `None` when the
/// source is not a valid expression.
type ParsedExpression = Option<(
    bool,
    Vec<String>,
    bool,
    Option<Vec<String>>,
    Option<Vec<StylePart>>,
)>;

struct ParseJob {
    candidate: String,
    reply: mpsc::SyncSender<std::thread::Result<ParsedExpression>>,
}

/// One long-lived parser thread with the deep stack `full_moon` needs, so a
/// new expression costs a channel round trip rather than a thread spawn.
fn parser_worker() -> Result<&'static mpsc::Sender<ParseJob>, ExpressionCompileError> {
    static WORKER: OnceLock<Result<mpsc::Sender<ParseJob>, String>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let (sender, jobs) = mpsc::channel::<ParseJob>();
            std::thread::Builder::new()
                .name("mesh-expression-parser".into())
                .stack_size(PARSER_STACK_BYTES)
                .spawn(move || {
                    for job in jobs {
                        let parsed = std::panic::catch_unwind(|| parse_expression(&job.candidate));
                        let _ = job.reply.send(parsed);
                    }
                })
                .map(|_| sender)
                .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|error| ExpressionCompileError::ParserThread(error.clone()))
}

fn parse_expression(candidate: &str) -> ParsedExpression {
    use full_moon::visitors::Visitor;
    full_moon::parse(candidate)
        .map(|ast| {
            let mut metadata = ExpressionMetadata::default();
            metadata.visit_ast(&ast);
            let reference = matches!(ast.nodes().last_stmt(), Some(full_moon::ast::LastStmt::Return(statement)) if statement.returns().iter().next().is_some_and(is_reference_expression)) && !metadata.calls_function;
            let mut references = metadata.references.into_iter().collect::<Vec<_>>();
            references.sort();
            let path = match ast.nodes().last_stmt() {
                Some(full_moon::ast::LastStmt::Return(statement)) => statement.returns().iter().next().and_then(reference_path),
                _ => None,
            };
            let style = match ast.nodes().last_stmt() {
                Some(full_moon::ast::LastStmt::Return(statement)) => {
                    statement.returns().iter().next().and_then(|expression| {
                        let mut parts = Vec::new();
                        collect_style_parts(expression, &mut parts)?;
                        parts
                            .iter()
                            .any(|part| matches!(part, StylePart::Declaration { .. }))
                            .then_some(parts)
                    })
                }
                _ => None,
            };
            (metadata.calls_function, references, reference, path, style)
        })
        .ok()
}

/// Parse and cache one expression. Repeated references from markup, preview,
/// and runtime setup return the same shared semantic value across threads.
pub fn compile_expression(
    source: &str,
) -> Result<SharedCompiledExpression, ExpressionCompileError> {
    let source = source.trim();
    if source.is_empty() {
        return Err(ExpressionCompileError::Empty);
    }
    if let Some(compiled) = expression_cache().get(source) {
        return Ok(compiled);
    }
    let non_ascii = first_non_ascii(source);

    let (reply, parsed) = mpsc::sync_channel(1);
    parser_worker()?
        .send(ParseJob {
            candidate: format!("return ({source})"),
            reply,
        })
        .map_err(|error| ExpressionCompileError::ParserThread(error.to_string()))?;
    let parsed = parsed
        .recv()
        .map_err(|error| ExpressionCompileError::ParserThread(error.to_string()))?
        .map_err(|_| {
            non_ascii.map_or(
                ExpressionCompileError::ParserPanicked,
                |(byte_offset, character)| ExpressionCompileError::NonAscii {
                    character,
                    byte_offset,
                },
            )
        })?;
    let Some((calls_function, references, is_reference, reference_path, style_parts)) = parsed
    else {
        return Err(non_ascii.map_or(
            ExpressionCompileError::Malformed,
            |(byte_offset, character)| ExpressionCompileError::NonAscii {
                character,
                byte_offset,
            },
        ));
    };

    let compiled = Arc::new(CompiledExpression {
        source: source.to_owned(),
        calls_function,
        references,
        is_reference,
        reference_path,
        style_parts,
    });
    // Another thread may have compiled the same source meanwhile; keep the
    // first so every consumer shares one value.
    let mut cache = expression_cache();
    if let Some(existing) = cache.get(source) {
        return Ok(existing);
    }
    cache.insert(source.to_owned(), Arc::clone(&compiled));
    Ok(compiled)
}

fn first_non_ascii(source: &str) -> Option<(usize, char)> {
    source
        .char_indices()
        .find(|(_, character)| !character.is_ascii())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_declaration_helper_is_not_a_component_call() {
        let plain = compile_expression(&format!(
            r#""gap: 2px; " .. {STYLE_DECLARATION_HELPER}("opacity", (fade))"#
        ))
        .unwrap();
        assert!(!plain.calls_function());
        assert_eq!(plain.referenced_identifiers(), ["fade"]);
        let nested =
            compile_expression(&format!(r#"{STYLE_DECLARATION_HELPER}("color", tint(x))"#))
                .unwrap();
        assert!(nested.calls_function(), "a call inside the value still counts");
        let chained =
            compile_expression(&format!(r#"{STYLE_DECLARATION_HELPER}("color", x)(y)"#)).unwrap();
        assert!(chained.calls_function());
    }

    #[test]
    fn style_directives_over_reference_paths_expose_their_parts() {
        let helper = STYLE_DECLARATION_HELPER;
        let expression = compile_expression(&format!(
            "\"width: 10px; \" .. {helper}(\"transform\", (bar.transform)) .. {helper}(\"opacity\", (fade))"
        ))
        .unwrap();
        assert_eq!(
            expression.style_parts(),
            Some(
                &[
                    StylePart::Literal("width: 10px; ".into()),
                    StylePart::Declaration {
                        property: "transform".into(),
                        path: vec!["bar".into(), "transform".into()],
                    },
                    StylePart::Declaration {
                        property: "opacity".into(),
                        path: vec!["fade".into()],
                    },
                ][..]
            )
        );
        for computed in [
            format!("\"\" .. {helper}(\"color\", tint(x))"),
            format!("\"\" .. {helper}(\"color\", x .. \"px\")"),
            format!("\"\" .. {helper}(\"color\", items[1])"),
            "\"a\" .. \"b\"".to_string(),
        ] {
            assert_eq!(compile_expression(&computed).unwrap().style_parts(), None, "{computed}");
        }
    }

    #[test]
    fn static_reference_paths_exclude_dynamic_or_computed_keys() {
        for (source, expected) in [
            ("item", Some(vec!["item"])),
            ("((item.nested.id))", Some(vec!["item", "nested", "id"])),
            ("item[index]", None),
            ("item.id .. suffix", None),
            ("key(item)", None),
            ("item:identifier()", None),
            ("function() return item.id end", None),
        ] {
            let expression = compile_expression(source).unwrap();
            assert_eq!(
                expression
                    .reference_path()
                    .map(|path| path.iter().map(String::as_str).collect::<Vec<_>>()),
                expected,
                "{source}"
            );
        }
    }

    #[test]
    fn callback_references_respect_lexical_scopes_and_initializers() {
        let expression = compile_expression(
            r#"function(event)
            local item = item
            local function recurse(n) if n > 0 then return recurse(n - 1) end end
            for i = 1, limit do consume(i, event) end
            for key, value in pairs(items) do consume(key, value) end
            repeat local done = check(item) until done
            return outside(event, item)
        end"#,
        )
        .unwrap();
        assert_eq!(
            expression.referenced_identifiers(),
            [
                "check", "consume", "item", "items", "limit", "outside", "pairs"
            ]
        );
    }

    #[test]
    fn callback_method_declarations_bind_self_and_parameters() {
        let expression = compile_expression(
            "function() function actions:pick(value) return self.base + value + external end end",
        )
        .unwrap();
        assert_eq!(expression.referenced_identifiers(), ["actions", "external"]);
        assert!(compile_expression("(actions.pick)").unwrap().is_reference());
        assert!(!expression.is_reference());
    }

    #[test]
    fn cache_stays_bounded_and_keeps_recent_expressions() {
        let hot = compile_expression("hot_value + 1").unwrap();
        for index in 0..MAX_CACHED_EXPRESSIONS * 2 {
            compile_expression(&format!("bounded_{index} + 1")).unwrap();
            if index % 64 == 0 {
                assert!(Arc::ptr_eq(
                    &hot,
                    &compile_expression("hot_value + 1").unwrap()
                ));
            }
        }
        assert!(expression_cache().len() <= MAX_CACHED_EXPRESSIONS);
    }

    // cargo test -p mesh-core-expression --release -- cold_expression_compile_profile --ignored --nocapture
    #[test]
    #[ignore = "release-only cold expression compile profile"]
    fn cold_expression_compile_profile() {
        let count = 2_000;
        let sources = |prefix: &str| {
            (0..count)
                .map(|index| format!("{prefix}_{index}.value and label(item, {index}) or fallback"))
                .collect::<Vec<_>>()
        };
        // The replaced path: a fresh deep-stack thread per new expression,
        // spawned and joined while the global cache lock is held.
        let lock = Mutex::new(HashMap::<String, ParsedExpression>::new());
        let spawned_sources = sources("spawned");
        let started = std::time::Instant::now();
        for source in &spawned_sources {
            let mut cache = lock.lock().unwrap();
            let candidate = format!("return ({source})");
            let parsed = std::thread::Builder::new()
                .stack_size(PARSER_STACK_BYTES)
                .spawn(move || parse_expression(&candidate))
                .unwrap()
                .join()
                .unwrap();
            cache.insert(source.clone(), parsed);
        }
        let spawned = started.elapsed();

        let worker_sources = sources("worker");
        let started = std::time::Instant::now();
        for source in &worker_sources {
            compile_expression(source).unwrap();
        }
        let worker = started.elapsed();
        let speedup = spawned.as_secs_f64() / worker.as_secs_f64();
        eprintln!(
            "{count} cold expressions: thread per parse {spawned:?}; parser worker {worker:?}; ratio {speedup:.2}x"
        );
        println!("MESH_PERF metric=expression_parser_worker_speedup value={speedup:.6}");
        assert!(speedup >= 1.2, "the parser worker should be at least 1.2x");
    }

    #[test]
    fn compiles_once_and_preserves_luau_semantics() {
        let first = compile_expression("0 or 'fallback'").unwrap();
        let second = compile_expression("0 or 'fallback'").unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(first.source(), "0 or 'fallback'");
    }

    #[test]
    fn malformed_expression_is_rejected() {
        assert_eq!(
            compile_expression("value +").unwrap_err(),
            ExpressionCompileError::Malformed
        );
    }

    #[test]
    fn non_ascii_expression_syntax_is_diagnosed_without_panicking() {
        for source in [
            "é + 1",
            "value .. é",
            "é == value",
            "é ~= value",
            "é < value",
            "é <= value",
            "é > value",
            "é >= value",
            "é and value",
            "é or value",
            "not é",
            "#é",
        ] {
            let byte_offset = source
                .char_indices()
                .find(|(_, character)| !character.is_ascii())
                .map(|(byte_offset, _)| byte_offset)
                .expect("test expression contains non-ASCII input");
            let result = std::panic::catch_unwind(|| compile_expression(source));
            let result = result.expect("non-ASCII expression scanning must not panic");
            assert_eq!(
                result,
                Err(ExpressionCompileError::NonAscii {
                    character: 'é',
                    byte_offset,
                }),
                "unexpected result for {source:?}"
            );
        }
    }

    #[test]
    fn unicode_string_literals_remain_valid_luau_expressions() {
        assert_eq!(compile_expression("'café'").unwrap().source(), "'café'");
    }
}
