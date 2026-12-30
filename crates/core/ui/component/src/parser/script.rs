use crate::{
    ComponentImport, ComponentImportTarget, ScriptAlias, ScriptAliasTarget, ScriptBlock,
    ScriptLang, ScriptMemberAccess, ScriptMetadata, ScriptSymbol, ScriptSymbolKind, SourceSpan,
};
use full_moon::{
    LuaVersion,
    ast::{
        Assignment, Call, Expression, Field, FunctionArgs, FunctionCall, FunctionDeclaration,
        Index, LocalAssignment, LocalFunction, Prefix, Return, Suffix, TableConstructor, Var,
    },
    tokenizer::{Lexer, LexerResult, Symbol, Token, TokenReference, TokenType},
    visitors::Visitor,
};
use std::collections::HashMap;

use super::ParseError;

const PARSER_STACK_BYTES: usize = 16 * 1024 * 1024;

/// Parse a script once for both component imports and AST-derived metadata.
pub(super) fn parse_script(
    source: &str,
) -> Result<(Vec<ComponentImport>, ScriptBlock), ParseError> {
    let (imports, script, error) = parse_script_recovering(source);
    match error {
        Some(error) => Err(error),
        None => Ok((imports, script)),
    }
}

pub(super) fn parse_script_for_tooling(source: &str) -> ScriptBlock {
    parse_script_recovering(source).1
}

/// Parse a script once into what tooling keeps and the error [`parse_script`]
/// rejects it with. The imports leave out a malformed `require` and every
/// alias that collides with an earlier one.
pub(super) fn parse_script_recovering(
    source: &str,
) -> (Vec<ComponentImport>, ScriptBlock, Option<ParseError>) {
    let ast = parse_ast(source);
    let mut visitor = ScriptVisitor::default();
    visitor.visit_ast(&ast);
    let mut error = visitor
        .invalid_require_span
        .map(|span| ParseError::InvalidImport {
            message: "require source must be a quoted string".into(),
            span,
        });
    let mut metadata = visitor.metadata;
    metadata.member_accesses.retain(|access| {
        access.path.len() >= 2
            && access.path.len() == access.spans.len()
            && access
                .spans
                .iter()
                .all(|span| span.start < span.end && span.end <= source.len())
    });
    visitor.members.recover(source, &mut metadata.member_accesses);
    for (alias, event) in visitor.interface_event_subscriptions {
        if let Some(interface) = metadata.interface_proxies.get(&alias) {
            push_unique_pair(
                &mut metadata.interface_event_subscriptions,
                (interface.clone(), event),
            );
        }
    }
    let require_imports = visitor.require_imports;

    let mut imports = Vec::new();
    let mut aliases = HashMap::new();
    for candidate in require_imports {
        if let Err(collision) = check_import_alias(
            &mut aliases,
            &candidate.import.alias,
            &candidate.import.target,
            candidate.import.span,
        ) {
            error.get_or_insert(collision);
            continue;
        }
        imports.push(candidate.import);
    }

    (
        imports,
        ScriptBlock {
            lang: ScriptLang::Luau,
            source: source.to_string(),
            metadata,
            span: SourceSpan::new(0, source.len()),
            line: 1,
        },
        error,
    )
}

/// Parse a template expression with the same Luau parser used for scripts and
/// return its root identifiers. Member names are represented as AST indexes,
/// so `state.value` contributes only `state`; strings and comments contribute
/// nothing.
pub fn referenced_identifiers(expr: &str) -> Vec<String> {
    on_parser_stack(|| {
        let source = format!("return {expr}");
        let Ok(ast) = full_moon::parse(&source) else {
            return Vec::new();
        };

        let mut visitor = IdentifierVisitor::default();
        visitor.visit_ast(&ast);
        visitor.identifiers
    })
}

fn check_import_alias(
    aliases: &mut HashMap<String, ComponentImportTarget>,
    alias: &str,
    target: &ComponentImportTarget,
    span: SourceSpan,
) -> Result<(), ParseError> {
    if let Some(existing) = aliases.get(alias) {
        let message = match (existing, target) {
            (
                ComponentImportTarget::ComponentLocal(_),
                ComponentImportTarget::ComponentModule(_),
            )
            | (
                ComponentImportTarget::ComponentModule(_) | ComponentImportTarget::ModulePath { .. },
                ComponentImportTarget::ComponentLocal(_),
            )
            | (
                ComponentImportTarget::ComponentLocal(_),
                ComponentImportTarget::ModulePath { .. },
            ) => format!(
                "import alias `{alias}` collides between local component and module component targets; imports share one namespace"
            ),
            _ => format!("duplicate import alias `{alias}`"),
        };
        return Err(ParseError::InvalidImport { message, span });
    }
    aliases.insert(alias.to_owned(), target.clone());
    Ok(())
}

fn parse_ast(source: &str) -> full_moon::ast::Ast {
    on_parser_stack(|| full_moon::parse_fallible(source, LuaVersion::new()).into_ast())
}

pub(super) fn on_parser_stack<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(PARSER_STACK_BYTES)
            .spawn_scoped(scope, work)
            .expect("spawn Luau parser thread")
            .join()
            .expect("Luau parser thread finished")
    })
}

#[derive(Debug)]
struct RequireImport {
    import: ComponentImport,
}

#[derive(Default)]
struct ScriptVisitor {
    members: MemberPaths,
    block_depth: usize,
    metadata: ScriptMetadata,
    require_imports: Vec<RequireImport>,
    invalid_require_span: Option<SourceSpan>,
    interface_event_subscriptions: Vec<(String, String)>,
}

impl Visitor for ScriptVisitor {
    fn visit_token(&mut self, token: &Token) {
        // TokenReference can report its main token twice, including before leading trivia.
        let start = token.start_position().bytes();
        let end = token.end_position().bytes();
        if start == self.members.covered && end > start {
            self.members.covered = end;
            self.members.observe(token);
        }
    }

    fn visit_block(&mut self, _: &full_moon::ast::Block) {
        self.block_depth += 1;
    }
    fn visit_block_end(&mut self, _: &full_moon::ast::Block) {
        self.block_depth -= 1;
    }
    fn visit_assignment(&mut self, assignment: &Assignment) {
        if assignment.variables().len() == 1 {
            if let Some(Var::Name(name)) = assignment.variables().iter().next() {
                if let Some(name_text) = identifier(name) {
                    push_unique(&mut self.metadata.state_vars, name_text.to_string());
                    self.push_symbol(name_text, ScriptSymbolKind::Variable, name);
                }
            }
        }
        self.visit_alias_assignment(assignment.variables(), assignment.expressions());
    }

    fn visit_local_assignment(&mut self, assignment: &LocalAssignment) {
        if self.block_depth == 1 {
            for name in assignment.names().iter().filter_map(identifier) {
                push_unique(&mut self.metadata.lexical_bindings, name.to_string());
            }
        }
        self.visit_alias_assignment(assignment.names(), assignment.expressions());

        let Some(name) = assignment.names().iter().next() else {
            return;
        };
        let Some(name_text) = identifier(name) else {
            return;
        };
        let statement_span = full_moon::node::Node::range(assignment)
            .map(position_span)
            .unwrap_or_else(|| token_span(name));
        let Some(expression) = assignment.expressions().iter().next() else {
            return;
        };

        if matches!(expression, Expression::Function(_)) {
            push_unique(&mut self.metadata.functions, name_text.to_string());
            self.push_symbol(name_text, ScriptSymbolKind::Function, name);
        }

        let Some((callee, arguments)) = direct_call(expression) else {
            return;
        };
        if !matches!(callee.as_str(), "require" | "import") {
            return;
        }

        let Some(source) = string_arguments(arguments).next() else {
            if callee == "require" {
                self.invalid_require_span = Some(statement_span);
            }
            return;
        };
        let has_extra_argument = argument_count(arguments) > 1;

        if callee == "require" {
            push_unique(&mut self.metadata.required_aliases, name_text.to_string());
            if has_extra_argument {
                self.invalid_require_span = Some(statement_span);
                return;
            }
            // Only a PascalCase name can be written as a tag, so every other
            // `@scope/name` or `@scope/name/path` require stays the plain
            // library load it is.
            let target = classify_import_target(&source).filter(|target| {
                !matches!(
                    target,
                    ComponentImportTarget::ComponentModule(_)
                        | ComponentImportTarget::ModulePath { .. }
                )
                    || name_text.chars().next().is_some_and(char::is_uppercase)
            });
            if let Some(target) = target {
                let target_span = first_string_span(arguments).unwrap_or(statement_span);
                self.require_imports.push(RequireImport {
                    import: ComponentImport {
                        alias: name_text.to_string(),
                        target: target.clone(),
                        span: statement_span,
                        alias_span: token_span(name),
                        target_span,
                    },
                });
                if let ComponentImportTarget::InterfaceApi { interface, .. } = target {
                    self.metadata
                        .interface_proxies
                        .insert(name_text.to_string(), interface);
                }
            }
        } else if !has_extra_argument {
            if let Some(ComponentImportTarget::InterfaceApi { interface, .. }) =
                classify_import_target(&source)
            {
                self.metadata
                    .interface_proxies
                    .insert(name_text.to_string(), interface);
            }
        }
    }

    fn visit_function_declaration(&mut self, function: &FunctionDeclaration) {
        let mut names = function.name().names().iter();
        let Some(name) = names.next() else {
            return;
        };
        if names.next().is_some() || function.name().method_name().is_some() {
            return;
        }
        let Some(name_text) = identifier(name) else {
            return;
        };
        push_unique(&mut self.metadata.functions, name_text.to_string());
        push_unique(&mut self.metadata.public_functions, name_text.to_string());
        if let Some(command) = name_text.strip_prefix("on_command_")
            && is_lua_identifier(command)
        {
            push_unique(&mut self.metadata.backend_commands, command.to_string());
        }
        self.push_symbol(name_text, ScriptSymbolKind::Function, name);
    }

    fn visit_local_function(&mut self, function: &LocalFunction) {
        if self.block_depth == 1
            && let Some(name) = identifier(function.name())
        {
            push_unique(&mut self.metadata.lexical_bindings, name.to_string());
        }
        let Some(name_text) = identifier(function.name()) else {
            return;
        };
        push_unique(&mut self.metadata.functions, name_text.to_string());
        self.push_symbol(name_text, ScriptSymbolKind::Function, function.name());
    }

    fn visit_function_call(&mut self, call: &FunctionCall) {
        if let Some(access) = function_call_access(call) {
            self.metadata.member_accesses.push(access);
        }
        let Some((callee, arguments)) = call_info(call) else {
            return;
        };
        if let Some(token) = first_string_argument_token(arguments)
            && let Ok(argument) = super::luau_literal::string(token)
        {
            self.metadata.string_calls.push(crate::ScriptStringCall {
                callee: callee.clone(),
                argument,
                span: token_span(token),
            });
        }
        if let Some(subscription) = interface_event_subscription(&callee) {
            push_unique_pair(&mut self.interface_event_subscriptions, subscription);
        }
        if callee == "mesh.service.emit"
            && let Some(table) = first_table_argument(arguments)
        {
            collect_table_fields(table, &mut self.metadata.backend_state_fields);
        }
        let mut values = string_arguments(arguments);

        if callee == "mesh.state.set" {
            if let Some(key) = values.next() {
                push_unique(&mut self.metadata.state_vars, key);
            }
        } else if callee == "mesh.service.bind" {
            if let (Some(service), Some(local)) = (values.next(), values.next()) {
                self.metadata.service_bindings.push((service, local));
            }
        } else if callee.ends_with(":bind") || callee.ends_with(".bind") {
            let service = callee
                .trim_end_matches(":bind")
                .trim_end_matches(".bind")
                .rsplit('.')
                .next()
                .unwrap_or_default()
                .to_string();
            if let Some(local) = values.nth(1) {
                self.metadata.service_bindings.push((service, local));
            }
        }
    }

    fn visit_var(&mut self, var: &Var) {
        let Var::Expression(expression) = var else {
            return;
        };
        if let Some(access) = var_access(expression) {
            self.metadata.member_accesses.push(access);
        }
    }

    fn visit_return(&mut self, return_statement: &Return) {
        if let Some(expression) = return_statement.returns().iter().next()
            && let Some(table) = table_constructor_expression(expression)
        {
            collect_table_fields(table, &mut self.metadata.backend_state_fields);
        }
    }
}

impl ScriptVisitor {
    fn push_symbol(&mut self, name: &str, kind: ScriptSymbolKind, token: &TokenReference) {
        if self
            .metadata
            .symbols
            .iter()
            .any(|symbol| symbol.name == name && symbol.kind == kind)
        {
            return;
        }
        self.metadata.symbols.push(ScriptSymbol {
            name: name.to_string(),
            kind,
            span: SourceSpan::new(token.start_position().bytes(), token.end_position().bytes()),
        });
    }

    fn visit_alias_assignment<T>(
        &mut self,
        names: &full_moon::ast::punctuated::Punctuated<T>,
        expressions: &full_moon::ast::punctuated::Punctuated<Expression>,
    ) where
        T: AssignmentName,
    {
        if names.len() != 1 {
            return;
        }
        let Some(alias) = names.iter().next().and_then(AssignmentName::name) else {
            return;
        };
        let Some(expression) = expressions.iter().next() else {
            return;
        };
        let Some(target) = alias_target(expression) else {
            return;
        };
        if self
            .metadata
            .element_ref_aliases
            .iter()
            .any(|existing| existing.alias == alias)
        {
            return;
        }
        self.metadata.element_ref_aliases.push(ScriptAlias {
            alias: alias.to_string(),
            target,
        });
    }
}

trait AssignmentName {
    fn name(&self) -> Option<&str>;
}

impl AssignmentName for TokenReference {
    fn name(&self) -> Option<&str> {
        identifier(self)
    }
}

impl AssignmentName for Var {
    fn name(&self) -> Option<&str> {
        match self {
            Var::Name(token) => identifier(token),
            Var::Expression(_) => None,
            _ => None,
        }
    }
}

#[derive(Default)]
struct IdentifierVisitor {
    identifiers: Vec<String>,
}

impl Visitor for IdentifierVisitor {
    fn visit_var(&mut self, var: &Var) {
        let Var::Name(token) = var else {
            return;
        };
        self.push_identifier(token);
    }

    fn visit_prefix(&mut self, prefix: &Prefix) {
        let Prefix::Name(token) = prefix else {
            return;
        };
        self.push_identifier(token);
    }
}

impl IdentifierVisitor {
    fn push_identifier(&mut self, token: &TokenReference) {
        let Some(name) = identifier(token) else {
            return;
        };
        if name == "t" || is_lua_keyword(name) || self.identifiers.iter().any(|item| item == name) {
            return;
        }
        self.identifiers.push(name.to_string());
    }
}

fn direct_call(expression: &Expression) -> Option<(String, &FunctionArgs)> {
    match expression {
        Expression::FunctionCall(call) => call_info(call),
        Expression::Parentheses { expression, .. } => direct_call(expression),
        _ => None,
    }
}

fn call_info(call: &FunctionCall) -> Option<(String, &FunctionArgs)> {
    let Prefix::Name(name) = call.prefix() else {
        return None;
    };
    let mut path = identifier(name)?.to_string();

    for suffix in call.suffixes() {
        match suffix {
            Suffix::Index(Index::Dot { name, .. }) => {
                path.push('.');
                path.push_str(identifier(name)?);
            }
            Suffix::Call(Call::AnonymousCall(arguments)) => return Some((path, arguments)),
            Suffix::Call(Call::MethodCall(method)) => {
                path.push(':');
                path.push_str(identifier(method.name())?);
                return Some((path, method.args()));
            }
            _ => return None,
        }
    }

    None
}

pub(crate) fn string_calls_in_expression(source: &str) -> Vec<crate::ScriptStringCall> {
    const PREFIX: &str = "return ";
    let mut calls = parse_script_for_tooling(&format!("{PREFIX}{source}"))
        .metadata
        .string_calls;
    for call in &mut calls {
        call.span.start = call.span.start.saturating_sub(PREFIX.len());
        call.span.end = call.span.end.saturating_sub(PREFIX.len());
    }
    calls
}

fn first_string_argument_token(arguments: &FunctionArgs) -> Option<&TokenReference> {
    match arguments {
        FunctionArgs::String(token) => Some(token),
        FunctionArgs::Parentheses { arguments, .. } => {
            let mut expression = arguments.iter().next()?;
            while let Expression::Parentheses {
                expression: inner, ..
            } = expression
            {
                expression = inner;
            }
            if let Expression::String(token) = expression {
                Some(token)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn string_arguments(arguments: &FunctionArgs) -> impl Iterator<Item = String> + '_ {
    let values = match arguments {
        FunctionArgs::Parentheses { arguments, .. } => arguments
            .iter()
            .filter_map(expression_string_literal)
            .collect::<Vec<_>>(),
        FunctionArgs::String(token) => string_literal(token).into_iter().collect(),
        FunctionArgs::TableConstructor(_) => Vec::new(),
        _ => Vec::new(),
    };
    values.into_iter()
}

fn argument_count(arguments: &FunctionArgs) -> usize {
    match arguments {
        FunctionArgs::Parentheses { arguments, .. } => arguments.len(),
        FunctionArgs::String(_) | FunctionArgs::TableConstructor(_) => 1,
        _ => 0,
    }
}

fn expression_string_literal(expression: &Expression) -> Option<String> {
    match expression {
        Expression::String(token) => string_literal(token),
        Expression::Parentheses { expression, .. } => expression_string_literal(expression),
        _ => None,
    }
}

/// The value Luau gives a string literal, with escapes and long-bracket
/// newlines decoded; `None` for a non-string or invalid literal.
fn string_literal(token: &TokenReference) -> Option<String> {
    super::luau_literal::string(token).ok()
}

fn identifier(token: &TokenReference) -> Option<&str> {
    match token.token_type() {
        TokenType::Identifier { identifier } => Some(identifier),
        _ => None,
    }
}

fn alias_target(expression: &Expression) -> Option<ScriptAliasTarget> {
    let path = expression_path(expression)?;
    if let Some(name) = path.strip_prefix("refs.") {
        if !name.is_empty()
            && name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            return Some(ScriptAliasTarget::Ref(name.to_string()));
        }
    }
    (path == "event.current_target").then_some(ScriptAliasTarget::CurrentTarget)
}

fn expression_path(expression: &Expression) -> Option<String> {
    let Expression::Var(Var::Expression(expression)) = expression else {
        return None;
    };
    let Prefix::Name(name) = expression.prefix() else {
        return None;
    };
    let mut path = identifier(name)?.to_string();
    for suffix in expression.suffixes() {
        let Suffix::Index(Index::Dot { name, .. }) = suffix else {
            return None;
        };
        path.push('.');
        path.push_str(identifier(name)?);
    }
    Some(path)
}

fn var_access(expression: &full_moon::ast::VarExpression) -> Option<ScriptMemberAccess> {
    let Prefix::Name(name) = expression.prefix() else {
        return None;
    };

    let mut path = vec![identifier(name)?.to_string()];
    let mut spans = vec![token_span(name)];
    for suffix in expression.suffixes() {
        let Suffix::Index(Index::Dot { name, .. }) = suffix else {
            return None;
        };
        path.push(identifier(name)?.to_string());
        spans.push(token_span(name));
    }
    (path.len() >= 2).then_some(ScriptMemberAccess { path, spans })
}

fn function_call_access(call: &FunctionCall) -> Option<ScriptMemberAccess> {
    let Prefix::Name(name) = call.prefix() else {
        return None;
    };

    let mut path = vec![identifier(name)?.to_string()];
    let mut spans = vec![token_span(name)];
    for suffix in call.suffixes() {
        let Suffix::Index(Index::Dot { name, .. }) = suffix else {
            break;
        };
        path.push(identifier(name)?.to_string());
        spans.push(token_span(name));
    }
    (path.len() >= 2).then_some(ScriptMemberAccess { path, spans })
}

#[derive(Default)]
struct MemberPaths {
    covered: usize,
    spans: Vec<SourceSpan>,
    lengths: Vec<usize>,
    current: usize,
    after_dot: bool,
}

impl MemberPaths {
    fn observe(&mut self, token: &Token) {
        let kind = token.token_type();
        if kind.is_trivia() {
            return;
        }
        if self.current > 0
            && !self.after_dot
            && matches!(
                kind,
                TokenType::Symbol {
                    symbol: Symbol::Dot
                }
            )
        {
            self.after_dot = true;
            return;
        }
        let name = matches!(kind, TokenType::Identifier { .. });
        if !self.after_dot || !name {
            self.finish_path();
        }
        if name {
            self.spans.push(SourceSpan::new(
                token.start_position().bytes(),
                token.end_position().bytes(),
            ));
            self.current += 1;
        }
        self.after_dot = false;
    }

    fn finish_path(&mut self) {
        match self.current {
            0 => (),
            1 => {
                self.spans.pop();
            }
            count => self.lengths.push(count),
        }
        self.current = 0;
    }

    fn recover(mut self, source: &str, accesses: &mut Vec<ScriptMemberAccess>) {
        let mut known = std::collections::HashSet::with_capacity(accesses.len());
        // The AST stores one maximal dotted prefix per root token.
        accesses.retain(|access| {
            let root = access.spans[0];
            known.insert((root.start, root.end))
        });
        // Partial ASTs can omit whole expressions during editing. Only reuse
        // tokens when the visitor accounted for every source byte in order.
        if self.covered != source.len() {
            self = Self::default();
            let mut lexer = Lexer::new(source, LuaVersion::new());
            while let Some(result) = lexer.consume() {
                match result {
                    LexerResult::Ok(token) | LexerResult::Recovered(token, _) => {
                        self.observe(&token)
                    }
                    LexerResult::Fatal(_) => return,
                }
            }
        }
        self.finish_path();
        let mut remaining = self.spans.as_slice();
        for count in self.lengths {
            let (spans, rest) = remaining.split_at(count);
            remaining = rest;
            if !known.contains(&(spans[0].start, spans[0].end)) {
                let path = spans
                    .iter()
                    .map(|span| source[span.start..span.end].to_owned())
                    .collect();
                accesses.push(ScriptMemberAccess {
                    path,
                    spans: spans.to_vec(),
                });
            }
        }
    }
}

fn push_unique(values: &mut Vec<String>, value: String) {
    if !values.iter().any(|existing| existing == &value) {
        values.push(value);
    }
}

fn push_unique_pair(values: &mut Vec<(String, String)>, value: (String, String)) {
    if !values.iter().any(|existing| existing == &value) {
        values.push(value);
    }
}

pub(super) fn has_method_candidate(source: &str) -> bool {
    // A comment can separate the method name from its colon.
    source.split(':').skip(1).any(|suffix| {
        let method = suffix.trim_start();
        method.starts_with("on") || method.starts_with("subscribe") || method.starts_with("--")
    })
}

pub(super) fn has_event_method(script: &str) -> bool {
    if !has_method_candidate(script) {
        return false;
    }
    let mut lexer = Lexer::new(script, LuaVersion::new());
    let mut after_colon = false;
    while let Some(result) = lexer.consume() {
        // Leave error recovery to the same parser that produces the metadata.
        let LexerResult::Ok(token) = result else {
            return true;
        };
        if after_colon && matches!(identifier(&token), Some("on" | "subscribe")) {
            return true;
        }
        after_colon = matches!(token.token_type(), TokenType::Symbol { symbol: Symbol::Colon });
    }
    false
}

fn interface_event_subscription(callee: &str) -> Option<(String, String)> {
    let (path, method) = callee.rsplit_once(':')?;
    let (alias, member) = path.split_once('.')?;
    let event = match method {
        "on" if !member.contains('.') => member,
        "subscribe" => member.strip_prefix("events.")?,
        _ => return None,
    };
    if event.is_empty()
        || event.contains('.')
        || !event
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_uppercase())
    {
        return None;
    }
    Some((alias.to_string(), event.to_string()))
}

fn first_table_argument(arguments: &FunctionArgs) -> Option<&TableConstructor> {
    match arguments {
        FunctionArgs::Parentheses { arguments, .. } => arguments
            .iter()
            .next()
            .and_then(table_constructor_expression),
        FunctionArgs::TableConstructor(table) => Some(table),
        FunctionArgs::String(_) => None,
        _ => None,
    }
}

fn table_constructor_expression(expression: &Expression) -> Option<&TableConstructor> {
    match expression {
        Expression::TableConstructor(table) => Some(table),
        Expression::Parentheses { expression, .. } => table_constructor_expression(expression),
        _ => None,
    }
}

fn collect_table_fields(table: &TableConstructor, fields: &mut Vec<String>) {
    for field in table.fields() {
        let Field::NameKey { key, .. } = field else {
            continue;
        };
        if let Some(name) = identifier(key) {
            push_unique(fields, name.to_string());
        }
    }
}

fn is_lua_identifier(value: &str) -> bool {
    let mut characters = value.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

fn token_span(token: &TokenReference) -> SourceSpan {
    SourceSpan::new(token.start_position().bytes(), token.end_position().bytes())
}

fn position_span(
    range: (
        full_moon::tokenizer::Position,
        full_moon::tokenizer::Position,
    ),
) -> SourceSpan {
    SourceSpan::new(range.0.bytes(), range.1.bytes())
}

fn first_string_span(arguments: &FunctionArgs) -> Option<SourceSpan> {
    match arguments {
        FunctionArgs::Parentheses { arguments, .. } => arguments.iter().find_map(|expression| {
            expression_string_literal(expression)
                .and_then(|_| full_moon::node::Node::range(expression).map(position_span))
        }),
        FunctionArgs::String(token) => Some(token_span(token)),
        _ => None,
    }
}

fn is_lua_keyword(value: &str) -> bool {
    matches!(
        value,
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

/// Split `@scope/name/path` into the module id and the path below it.
pub fn split_module_path(source: &str) -> Option<(&str, &str)> {
    let body = source.strip_prefix('@')?;
    let (scope, rest) = body.split_once('/')?;
    let (name, path) = rest.split_once('/')?;
    if scope.is_empty() || name.is_empty() || path.is_empty() || body.contains('@') {
        return None;
    }
    Some((&source[..1 + scope.len() + 1 + name.len()], path))
}

fn is_scoped_module_id(source: &str) -> bool {
    let Some(body) = source.strip_prefix('@') else {
        return false;
    };
    let Some((scope, name)) = body.split_once('/') else {
        return false;
    };
    !scope.is_empty() && !name.is_empty() && !name.contains('/') && !body.contains('@')
}

fn classify_import_target(source: &str) -> Option<ComponentImportTarget> {
    if source.starts_with("./")
        || source.starts_with("../")
        || source.starts_with('/')
        || source.starts_with("@src/")
    {
        return Some(ComponentImportTarget::ComponentLocal(source.to_string()));
    }
    if is_scoped_module_id(source) {
        return Some(ComponentImportTarget::ComponentModule(source.to_string()));
    }
    if let Some((module, path)) = split_module_path(source) {
        return Some(ComponentImportTarget::ModulePath {
            module: module.to_string(),
            path: path.to_string(),
        });
    }
    if source.starts_with("mesh.") {
        let (interface, version) = source
            .split_once('@')
            .map(|(interface, version)| (interface, Some(version.to_string())))
            .unwrap_or((source, None));
        if interface.len() > "mesh.".len() {
            return Some(ComponentImportTarget::InterfaceApi {
                interface: interface.to_string(),
                version,
            });
        }
    }
    None
}

#[test]
fn member_recovery_preserves_byte_spans_and_ignores_trivia() {
    let source = "local text = 'λ.hidden'\nfunction panel -- fake.path\n .open() end\nlocal value = refs.items[1]";
    let script = parse_script_for_tooling(source);
    let paths = &script.metadata.member_accesses;
    assert_eq!(paths.len(), 2);
    for expected in [["panel", "open"], ["refs", "items"]] {
        let access = paths.iter().find(|access| access.path == expected).unwrap();
        for (span, name) in access.spans.iter().zip(expected) {
            assert_eq!(&source[span.start..span.end], name);
        }
    }
}

#[test]
fn unfinished_member_recovery_keeps_each_occurrence_once() {
    let script = parse_script_for_tooling("local x = model.value\nmodel.value.");
    let paths = &script.metadata.member_accesses;
    assert_eq!(paths.len(), 2);
    assert!(paths.iter().all(|access| access.path == ["model", "value"]));
    assert_ne!(paths[0].spans, paths[1].spans);
}

#[test]
fn scoped_module_requires_outside_mesh_scope_parse_as_component_modules() {
    let source = r#"
<template>
  <AliceWidget />
  <AliceView />
</template>
<script lang="luau">
local AliceWidget = require("@alice/widget")
local AliceView = require("@alice/widget/view")
local Local = require("@src/local.mesh")
</script>
"#;
    let file = super::parse_component(source).unwrap();
    let targets: Vec<_> = file
        .imports
        .iter()
        .map(|import| (import.alias.as_str(), import.target.clone()))
        .collect();
    assert_eq!(
        targets,
        vec![
            (
                "AliceWidget",
                ComponentImportTarget::ComponentModule("@alice/widget".into()),
            ),
            (
                "AliceView",
                ComponentImportTarget::ModulePath {
                    module: "@alice/widget".into(),
                    path: "view".into(),
                },
            ),
            (
                "Local",
                ComponentImportTarget::ComponentLocal("@src/local.mesh".into()),
            ),
        ]
    );
    assert_eq!(classify_import_target("@/widget"), None);
    assert_eq!(classify_import_target("@alice/"), None);
    assert_eq!(classify_import_target("@alice/widget@1.0"), None);
}

#[test]
#[ignore = "release profile for component script metadata"]
fn member_recovery_profile() {
    let source = (0..256)
        .map(|index| format!("local v{index} = refs.panel{index}.value + model.count -- field\n"))
        .collect::<String>();
    for _ in 0..5 {
        let start = std::time::Instant::now();
        for _ in 0..20 {
            let (_, script) = parse_script(&source).unwrap();
            assert_eq!(script.metadata.member_accesses.len(), 512);
        }
        eprintln!("metadata {:.3}", start.elapsed().as_secs_f64() * 1000.0);
    }
}
