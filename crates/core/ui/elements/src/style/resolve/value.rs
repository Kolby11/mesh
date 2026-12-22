use super::StyleResolver;
use super::cache::*;
use super::index::*;
use crate::style::parse::*;
#[cfg(test)]
use crate::style::*;
use mesh_core_component::style::{StyleValue, prop_variable_key};
use mesh_core_theme::TokenValue;
use smallvec::SmallVec;
use smol_str::SmolStr;
use std::collections::HashMap;
use std::sync::Arc;

/// Deepest chain of nested custom-property or prop references one value may
/// follow.
pub(super) const MAX_REFERENCE_DEPTH: usize = 64;
/// Total references one value may resolve, counting repeats; a chain whose
/// values each reference the next one twice would otherwise grow exponentially.
pub(super) const MAX_REFERENCE_STEPS: usize = 4096;

/// Distinct (theme revision, token) misses remembered before the set resets.
const MAX_REMEMBERED_TOKEN_MISSES: usize = 4096;

/// Whether this is the first miss of `token` under the theme revision, so a
/// missing token is reported once per theme rather than once per node and
/// restyle.
fn first_miss_for_theme_revision(revision: u64, token: &str) -> bool {
    static MISSES: std::sync::Mutex<Option<std::collections::HashSet<(u64, Box<str>)>>> =
        std::sync::Mutex::new(None);
    let mut misses = MISSES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let misses = misses.get_or_insert_with(Default::default);
    let key = (revision, Box::<str>::from(token));
    if misses.contains(&key) {
        return false;
    }
    if misses.len() >= MAX_REMEMBERED_TOKEN_MISSES {
        misses.clear();
    }
    misses.insert(key);
    true
}

#[derive(Debug, Default)]
pub struct ResolutionContext {
    stack: SmallVec<[SmolStr; 2]>,
    cycles: Vec<Vec<SmolStr>>,
    steps: usize,
}

impl ResolutionContext {
    fn charge(&mut self) -> Result<(), String> {
        self.steps += 1;
        if self.steps > MAX_REFERENCE_STEPS {
            return Err(format!(
                "CSS custom-property references exceed {MAX_REFERENCE_STEPS} resolution steps"
            ));
        }
        Ok(())
    }

    fn depth_exceeded(&self) -> Option<String> {
        (self.stack.len() >= MAX_REFERENCE_DEPTH).then(|| {
            format!(
                "CSS custom-property reference chain exceeds {MAX_REFERENCE_DEPTH} levels at {}",
                self.stack.last().map(SmolStr::as_str).unwrap_or_default()
            )
        })
    }

    fn enter(&mut self, name: &str) -> bool {
        if let Some(start) = self.stack.iter().position(|entry| entry.as_str() == name) {
            let mut cycle = self.stack[start..].to_vec();
            cycle.push(SmolStr::new(name));
            if !self.cycles.iter().any(|known| known == &cycle) {
                self.cycles.push(cycle);
            }
            return false;
        }

        self.stack.push(SmolStr::new(name));
        true
    }

    fn leave(&mut self, name: &str) {
        debug_assert_eq!(self.stack.last().map(SmolStr::as_str), Some(name));
        self.stack.pop();
    }

    fn cycle_message(&self, name: &str) -> String {
        let start = self
            .stack
            .iter()
            .position(|entry| entry.as_str() == name)
            .unwrap_or(0);
        let mut cycle = self.stack[start..].to_vec();
        cycle.push(SmolStr::new(name));
        format!(
            "cyclic CSS custom-property reference: {}",
            cycle.join(" -> ")
        )
    }

    pub(super) fn take_cycle_messages(&mut self) -> impl Iterator<Item = String> + '_ {
        self.cycles.drain(..).map(|cycle| {
            format!(
                "cyclic CSS custom-property reference: {}",
                cycle.join(" -> ")
            )
        })
    }
}

pub(super) fn split_reference(contents: &str) -> (&str, Option<&str>) {
    let mut depth = 0usize;
    for (index, character) in contents.char_indices() {
        match character {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => return (&contents[..index], Some(&contents[index + 1..])),
            _ => {}
        }
    }
    (contents, None)
}

fn function_end(value: &str, contents_start: usize) -> Option<usize> {
    let mut depth = 1usize;
    for (offset, character) in value[contents_start..].char_indices() {
        let index = contents_start + offset;
        match character {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

impl<'a> StyleResolver<'a> {
    pub(super) fn resolve_font_family_reference(&self, family: &str) -> String {
        let Some((pack_id, role)) = family.split_once('/') else {
            return family.to_owned();
        };
        if pack_id.is_empty() || role.is_empty() {
            return family.to_owned();
        }
        let token_name = format!("mesh.font.{pack_id}.{role}");
        match self.theme.resolve_token_value(&token_name) {
            Ok(Some(TokenValue::String(resolved))) => resolved,
            Ok(Some(TokenValue::Number(_))) | Ok(Some(TokenValue::Bool(_))) | Ok(None) | Err(_) => {
                family.to_owned()
            }
        }
    }

    pub fn resolve_value(&self, value: &StyleValue) -> String {
        self.resolve_value_with_variables(value, empty_variables())
    }

    pub(super) fn resolve_value_with_variables(
        &self,
        value: &StyleValue,
        variables: &HashMap<String, StyleValue>,
    ) -> String {
        self.resolve_value_with_variables_mode(value, variables, false)
    }

    pub(super) fn resolve_value_with_variables_mode(
        &self,
        value: &StyleValue,
        variables: &HashMap<String, StyleValue>,
        strict_animation_tokens: bool,
    ) -> String {
        let mut context = ResolutionContext::default();
        self.resolve_value_with_variables_mode_context(
            value,
            variables,
            strict_animation_tokens,
            &mut context,
        )
        .unwrap_or_default()
    }

    pub(super) fn resolve_value_with_variables_mode_context(
        &self,
        value: &StyleValue,
        variables: &HashMap<String, StyleValue>,
        strict_animation_tokens: bool,
        context: &mut ResolutionContext,
    ) -> Result<String, String> {
        match value {
            StyleValue::Literal(s) => self.resolve_embedded_references_cached_context(
                s,
                variables,
                strict_animation_tokens,
                context,
            ),
            StyleValue::Var(name) => {
                self.resolve_var_reference(name, variables, strict_animation_tokens, context)
            }
            StyleValue::Prop(name) => {
                self.resolve_prop_reference(name, variables, strict_animation_tokens, context)
            }
        }
    }

    fn resolve_var_reference(
        &self,
        contents: &str,
        variables: &HashMap<String, StyleValue>,
        strict_animation_tokens: bool,
        context: &mut ResolutionContext,
    ) -> Result<String, String> {
        let (name, fallback) = split_reference(contents);
        if let Err(error) = context.charge() {
            return self.resolve_fallback_or_error(
                fallback,
                error,
                variables,
                strict_animation_tokens,
                context,
            );
        }
        self.resolve_named_reference(name, fallback, variables, strict_animation_tokens, context)
    }

    fn resolve_prop_reference(
        &self,
        contents: &str,
        variables: &HashMap<String, StyleValue>,
        strict_animation_tokens: bool,
        context: &mut ResolutionContext,
    ) -> Result<String, String> {
        let (name, fallback) = split_reference(contents);
        if let Err(error) = context.charge() {
            return self.resolve_fallback_or_error(
                fallback,
                error,
                variables,
                strict_animation_tokens,
                context,
            );
        }
        let name = name.trim();
        if name.is_empty() {
            return Err("empty component prop reference".to_string());
        }

        let key = prop_variable_key(name);
        let Some(value) = self.lookup_variable(variables, &key) else {
            return fallback
                .map(|fallback| {
                    self.resolve_value_with_variables_mode_context(
                        &StyleValue::Literal(fallback.trim().to_owned()),
                        variables,
                        strict_animation_tokens,
                        context,
                    )
                })
                .unwrap_or_else(|| Ok(String::new()));
        };

        if let Some(error) = context.depth_exceeded() {
            return self.resolve_fallback_or_error(
                fallback,
                error,
                variables,
                strict_animation_tokens,
                context,
            );
        }
        if !context.enter(&key) {
            return self.resolve_fallback_or_error(
                fallback,
                context.cycle_message(&key),
                variables,
                strict_animation_tokens,
                context,
            );
        }
        let result = self.resolve_value_with_variables_mode_context(
            value,
            variables,
            strict_animation_tokens,
            context,
        );
        context.leave(&key);
        match result {
            Ok(value) => Ok(value),
            Err(error) => self.resolve_fallback_or_error(
                fallback,
                error,
                variables,
                strict_animation_tokens,
                context,
            ),
        }
    }

    fn resolve_named_reference(
        &self,
        name: &str,
        fallback: Option<&str>,
        variables: &HashMap<String, StyleValue>,
        strict_animation_tokens: bool,
        context: &mut ResolutionContext,
    ) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("empty CSS variable reference".to_string());
        }

        let result = if let Some(value) = self.lookup_variable(variables, name) {
            if let Some(error) = context.depth_exceeded() {
                Err(error)
            } else if !context.enter(name) {
                Err(context.cycle_message(name))
            } else {
                let result = self.resolve_value_with_variables_mode_context(
                    value,
                    variables,
                    strict_animation_tokens,
                    context,
                );
                context.leave(name);
                result
            }
        } else if fallback.is_some()
            && matches!(
                self.cached_theme_token_value(name),
                CachedThemeTokenValue::Missing | CachedThemeTokenValue::Error(_)
            )
        {
            Err(format!("unresolved CSS variable reference '{name}'"))
        } else {
            self.resolve_theme_reference(name, strict_animation_tokens)
        };

        match result {
            Ok(value)
                if strict_animation_tokens
                    && value.trim().parse::<f32>().is_ok()
                    && self
                        .cached_theme_token_name(name)
                        .starts_with("animation.duration.") =>
            {
                Ok(format!("{}ms", value.trim()))
            }
            Ok(value) => Ok(value),
            Err(error) => self.resolve_fallback_or_error(
                fallback,
                error,
                variables,
                strict_animation_tokens,
                context,
            ),
        }
    }

    fn resolve_fallback_or_error(
        &self,
        fallback: Option<&str>,
        error: String,
        variables: &HashMap<String, StyleValue>,
        strict_animation_tokens: bool,
        context: &mut ResolutionContext,
    ) -> Result<String, String> {
        fallback
            .map(|fallback| {
                self.resolve_value_with_variables_mode_context(
                    &StyleValue::Literal(fallback.trim().to_owned()),
                    variables,
                    strict_animation_tokens,
                    context,
                )
            })
            .unwrap_or(Err(error))
    }

    #[cfg(test)]
    pub(super) fn with_resolved_str<R>(
        &self,
        value: &StyleValue,
        variables: &HashMap<String, StyleValue>,
        read: impl FnOnce(&str) -> R,
    ) -> R {
        if let Some(resolved) = self.resolve_simple_str_with_variables(value, variables, 0) {
            return read(resolved);
        }
        let resolved = self.resolve_value_with_variables(value, variables);
        read(&resolved)
    }

    pub(super) fn with_resolved_str_context<R>(
        &self,
        value: &StyleValue,
        variables: &HashMap<String, StyleValue>,
        context: &mut ResolutionContext,
        read: impl FnOnce(&str) -> R,
    ) -> R {
        let resolved = match self
            .resolve_value_with_variables_mode_context(value, variables, false, context)
        {
            Ok(resolved) => resolved,
            Err(_) => String::new(),
        };
        read(&resolved)
    }

    #[cfg(test)]
    pub(super) fn resolve_simple_str_with_variables<'b>(
        &'b self,
        value: &'b StyleValue,
        variables: &'b HashMap<String, StyleValue>,
        depth: u8,
    ) -> Option<&'b str> {
        if depth > 16 {
            return None;
        }
        match value {
            StyleValue::Literal(value) => {
                if references_style_function(value) {
                    None
                } else {
                    Some(value.as_str())
                }
            }
            StyleValue::Var(name) => {
                if let Some(value) = self.lookup_variable(variables, name) {
                    return self.resolve_simple_str_with_variables(
                        value,
                        variables,
                        depth.saturating_add(1),
                    );
                }
                let token_name = self.cached_theme_token_name(name);
                match self.theme.token(&token_name) {
                    Some(TokenValue::String(value)) => Some(value.as_str()),
                    Some(TokenValue::Number(_)) | Some(TokenValue::Bool(_)) | None => None,
                }
            }
            StyleValue::Prop(name) => self
                .lookup_variable(variables, &prop_variable_key(name))
                .and_then(|value| {
                    self.resolve_simple_str_with_variables(
                        value,
                        variables,
                        depth.saturating_add(1),
                    )
                }),
        }
    }

    pub(super) fn resolve_theme_reference(
        &self,
        name: &str,
        strict_animation_tokens: bool,
    ) -> Result<String, String> {
        match self.cached_theme_token_value(name) {
            CachedThemeTokenValue::String(s) => Ok(s.to_string()),
            CachedThemeTokenValue::Number(n) => Ok(format!("{n}")),
            CachedThemeTokenValue::Bool(b) => Ok(format!("{b}")),
            CachedThemeTokenValue::Error(error) => Err(error.to_string()),
            CachedThemeTokenValue::Missing => {
                let token_name = self.cached_theme_token_name(name);
                if strict_animation_tokens && token_name.starts_with("animation.") {
                    return Err(token_name.to_string());
                }
                if first_miss_for_theme_revision(self.theme.revision(), &token_name) {
                    tracing::warn!("unresolved theme token: {token_name}");
                }
                Ok(String::new())
            }
        }
    }

    #[cfg(test)]
    pub(super) fn resolve_embedded_references_cached(
        &self,
        value: &str,
        variables: &HashMap<String, StyleValue>,
        strict_animation_tokens: bool,
    ) -> Result<String, String> {
        let mut context = ResolutionContext::default();
        self.resolve_embedded_references_cached_context(
            value,
            variables,
            strict_animation_tokens,
            &mut context,
        )
    }

    pub(super) fn resolve_embedded_references_cached_context(
        &self,
        value: &str,
        variables: &HashMap<String, StyleValue>,
        strict_animation_tokens: bool,
        context: &mut ResolutionContext,
    ) -> Result<String, String> {
        let mut output = String::with_capacity(value.len());
        let mut rest = value;

        loop {
            let Some((start, is_prop)) = next_unquoted_reference(rest) else {
                break;
            };

            output.push_str(&rest[..start]);
            let prefix_len = if is_prop { "prop(".len() } else { "var(".len() };
            let reference_start = start + prefix_len;
            let Some(end) = function_end(rest, reference_start) else {
                output.push_str(&rest[start..]);
                return Ok(output);
            };

            let contents = &rest[reference_start..end];
            let resolved = if is_prop {
                self.resolve_prop_reference(contents, variables, strict_animation_tokens, context)?
            } else {
                self.resolve_var_reference(contents, variables, strict_animation_tokens, context)?
            };
            output.push_str(&resolved);
            rest = &rest[end + 1..];
        }

        output.push_str(rest);
        Ok(output)
    }

    /// The `animation` shorthand, where a bare number is an iteration count:
    /// duration tokens, which themes store without a unit, resolve to `ms`.
    pub(super) fn resolve_animation_shorthand(
        &self,
        value: &StyleValue,
        variables: &HashMap<String, StyleValue>,
        context: &mut ResolutionContext,
    ) -> String {
        self.resolve_value_with_variables_mode_context(value, variables, true, context)
            .or_else(|_| {
                self.resolve_value_with_variables_mode_context(value, variables, false, context)
            })
            .unwrap_or_default()
    }

    pub(super) fn validate_animation_value_with_variables_context(
        &self,
        value: &StyleValue,
        variables: &HashMap<String, StyleValue>,
        context: &mut ResolutionContext,
    ) -> Result<(), String> {
        self.resolve_value_with_variables_mode_context(value, variables, true, context)
            .map(|_| ())
    }

    #[cfg(test)]
    pub(super) fn resolve_color_with_variables(
        &self,
        value: &StyleValue,
        variables: &HashMap<String, StyleValue>,
    ) -> Color {
        let mut context = ResolutionContext::default();
        self.resolve_color_with_variables_context(value, variables, &mut context)
    }

    #[cfg(test)]
    pub(super) fn resolve_color_with_variables_context(
        &self,
        value: &StyleValue,
        variables: &HashMap<String, StyleValue>,
        context: &mut ResolutionContext,
    ) -> Color {
        match self.resolve_color_value_with_variables_context(value, variables, context) {
            ColorValue::Color(color) => color,
            ColorValue::Current => Color::TRANSPARENT,
        }
    }

    /// Like [`Self::resolve_color_with_variables_context`], keeping
    /// `currentColor` for the caller to resolve against the node's `color`.
    pub(super) fn resolve_color_value_with_variables_context(
        &self,
        value: &StyleValue,
        variables: &HashMap<String, StyleValue>,
        context: &mut ResolutionContext,
    ) -> ColorValue {
        self.resolve_color_with_variables_inner(value, variables, 0, context)
            .unwrap_or_else(|| {
                match self
                    .resolve_value_with_variables_mode_context(value, variables, false, context)
                {
                    Ok(resolved) => {
                        parse_color_value(&resolved).unwrap_or(ColorValue::TRANSPARENT)
                    }
                    Err(_) => ColorValue::TRANSPARENT,
                }
            })
    }

    pub(super) fn resolve_color_with_variables_inner(
        &self,
        value: &StyleValue,
        variables: &HashMap<String, StyleValue>,
        depth: u8,
        context: &mut ResolutionContext,
    ) -> Option<ColorValue> {
        if depth > 16 {
            return None;
        }
        match value {
            StyleValue::Literal(value) => {
                if references_style_function(value) {
                    None
                } else {
                    Some(parse_color_value(value).unwrap_or(ColorValue::TRANSPARENT))
                }
            }
            StyleValue::Var(name) if name.contains(',') => {
                let resolved = self
                    .resolve_value_with_variables_mode_context(value, variables, false, context)
                    .ok()?;
                Some(parse_color_value(&resolved).unwrap_or(ColorValue::TRANSPARENT))
            }
            StyleValue::Var(name) => {
                if let Some(value) = self.lookup_variable(variables, name) {
                    if !context.enter(name) {
                        return None;
                    }
                    let result = self.resolve_color_with_variables_inner(
                        value,
                        variables,
                        depth.saturating_add(1),
                        context,
                    );
                    context.leave(name);
                    return result;
                }
                match self.cached_theme_token_value(name) {
                    CachedThemeTokenValue::String(value) => Some(value.color),
                    CachedThemeTokenValue::Number(_) | CachedThemeTokenValue::Bool(_) => {
                        Some(ColorValue::TRANSPARENT)
                    }
                    CachedThemeTokenValue::Error(_) => None,
                    CachedThemeTokenValue::Missing => None,
                }
            }
            StyleValue::Prop(name) => {
                let key = prop_variable_key(name);
                let value = self.lookup_variable(variables, &key)?;
                if !context.enter(&key) {
                    return None;
                }
                let result = self.resolve_color_with_variables_inner(
                    value,
                    variables,
                    depth.saturating_add(1),
                    context,
                );
                context.leave(&key);
                result
            }
        }
    }

    #[cfg(test)]
    pub(super) fn resolve_number_with_variables(
        &self,
        value: &StyleValue,
        variables: &HashMap<String, StyleValue>,
    ) -> f32 {
        let mut context = ResolutionContext::default();
        self.resolve_number_with_variables_context(value, variables, &mut context)
    }

    pub(super) fn resolve_number_with_variables_context(
        &self,
        value: &StyleValue,
        variables: &HashMap<String, StyleValue>,
        context: &mut ResolutionContext,
    ) -> f32 {
        self.resolve_number_with_variables_inner(value, variables, 0, context)
            .unwrap_or_else(|| {
                match self
                    .resolve_value_with_variables_mode_context(value, variables, false, context)
                {
                    Ok(resolved) => parse_px(&resolved),
                    Err(_) => 0.0,
                }
            })
    }

    pub(super) fn resolve_number_with_variables_inner(
        &self,
        value: &StyleValue,
        variables: &HashMap<String, StyleValue>,
        depth: u8,
        context: &mut ResolutionContext,
    ) -> Option<f32> {
        if depth > 16 {
            return None;
        }
        match value {
            StyleValue::Literal(value) => {
                if references_style_function(value) {
                    None
                } else {
                    Some(parse_px(value))
                }
            }
            StyleValue::Var(name) if name.contains(',') => {
                let resolved = self
                    .resolve_value_with_variables_mode_context(value, variables, false, context)
                    .ok()?;
                Some(parse_px(&resolved))
            }
            StyleValue::Var(name) => {
                if let Some(value) = self.lookup_variable(variables, name) {
                    if !context.enter(name) {
                        return None;
                    }
                    let result = self.resolve_number_with_variables_inner(
                        value,
                        variables,
                        depth.saturating_add(1),
                        context,
                    );
                    context.leave(name);
                    return result;
                }
                match self.cached_theme_token_value(name) {
                    CachedThemeTokenValue::Number(value) => Some(value as f32),
                    CachedThemeTokenValue::String(value) => Some(value.number),
                    CachedThemeTokenValue::Bool(_) => Some(0.0),
                    CachedThemeTokenValue::Error(_) => None,
                    CachedThemeTokenValue::Missing => None,
                }
            }
            StyleValue::Prop(name) => {
                let key = prop_variable_key(name);
                let value = self.lookup_variable(variables, &key)?;
                if !context.enter(&key) {
                    return None;
                }
                let result = self.resolve_number_with_variables_inner(
                    value,
                    variables,
                    depth.saturating_add(1),
                    context,
                );
                context.leave(&key);
                result
            }
        }
    }

    pub(super) fn lookup_variable<'b>(
        &'b self,
        variables: &'b HashMap<String, StyleValue>,
        name: &str,
    ) -> Option<&'b StyleValue> {
        variables.get(name).or_else(|| self.props.get(name))
    }

    pub(super) fn cached_theme_token_name(&self, reference: &str) -> Arc<str> {
        if let Some(name) = self.theme_reference_cache.borrow().get(reference) {
            return Arc::clone(name);
        }
        let name = Arc::<str>::from(mesh_core_theme::canonical_token_name(reference));
        self.theme_reference_cache
            .borrow_mut()
            .insert(reference.to_owned(), Arc::clone(&name));
        name
    }

    pub(super) fn cached_theme_token_value(&self, reference: &str) -> CachedThemeTokenValue {
        let reference = reference.trim();
        if let Some(value) = self.theme_value_cache.borrow().get(reference) {
            return value.clone();
        }
        let value = SHARED_THEME_VALUE_CACHE.with(|cache| {
            if let Some(value) = cache
                .borrow_mut()
                .get_mut(&self.theme.revision())
                .and_then(|values| values.get(reference))
                .cloned()
            {
                return value;
            }
            let token_name = self.cached_theme_token_name(reference);
            let value =
                CachedThemeTokenValue::from_resolution(self.theme.resolve_token_value(&token_name));
            let mut cache = cache.borrow_mut();
            if cache.get(&self.theme.revision()).is_none() {
                cache.insert(
                    self.theme.revision(),
                    crate::lru::LruCache::new(MAX_SHARED_THEME_VALUES),
                );
            }
            cache
                .get_mut(&self.theme.revision())
                .unwrap()
                .insert(Arc::from(reference), value.clone());
            value
        });
        self.theme_value_cache
            .borrow_mut()
            .insert(reference.to_owned(), value.clone());
        value
    }

    pub(super) fn cached_theme_token_error(&self, reference: &str) -> Option<String> {
        match self.cached_theme_token_value(reference) {
            CachedThemeTokenValue::Error(error) => Some(error.to_string()),
            CachedThemeTokenValue::Missing
            | CachedThemeTokenValue::String(_)
            | CachedThemeTokenValue::Number(_)
            | CachedThemeTokenValue::Bool(_) => None,
        }
    }
}

/// The first `var(` or `prop(` in `value` that is not inside a quoted
/// string, and whether it is `prop(`. Quoted text such as an asset filename
/// is literal. A quote with no closing partner is an ordinary character.
fn next_unquoted_reference(value: &str) -> Option<(usize, bool)> {
    let bytes = value.as_bytes();
    let mut cursor = 0;
    while cursor < bytes.len() {
        match bytes[cursor] {
            quote @ (b'"' | b'\'') => {
                let mut end = cursor + 1;
                let mut closed = None;
                while end < bytes.len() {
                    match bytes[end] {
                        b'\\' => end += 1,
                        byte if byte == quote => {
                            closed = Some(end);
                            break;
                        }
                        _ => {}
                    }
                    end += 1;
                }
                cursor = closed.unwrap_or(cursor) + 1;
            }
            b'v' if bytes[cursor..].starts_with(b"var(") => return Some((cursor, false)),
            b'p' if bytes[cursor..].starts_with(b"prop(") => return Some((cursor, true)),
            _ => cursor += 1,
        }
    }
    None
}

#[cfg(test)]
mod reference_scan_tests {
    use super::next_unquoted_reference;

    #[test]
    fn references_inside_quoted_text_are_literal() {
        assert_eq!(next_unquoted_reference("1px var(--a)"), Some((4, false)));
        assert_eq!(
            next_unquoted_reference("prop(size) var(--a)"),
            Some((0, true))
        );
        assert_eq!(
            next_unquoted_reference(r#"url("assets/var(--missing).png")"#),
            None
        );
        assert_eq!(
            next_unquoted_reference(r#"url('a\'var(--x).png') var(--tint)"#),
            Some((23, false))
        );
        assert_eq!(
            next_unquoted_reference(r#""Noto Sans", var(--font-ui)"#),
            Some((13, false))
        );
        assert_eq!(next_unquoted_reference("it's var(--a)"), Some((5, false)));
    }
}

#[cfg(test)]
mod tests {
    use super::{ResolutionContext, first_miss_for_theme_revision};

    #[test]
    fn a_missing_token_is_reported_once_per_theme_revision() {
        let token = "test.once-per-revision-token";
        assert!(first_miss_for_theme_revision(u64::MAX - 7, token));
        assert!(!first_miss_for_theme_revision(u64::MAX - 7, token));
        assert!(!first_miss_for_theme_revision(u64::MAX - 7, token));
        assert!(first_miss_for_theme_revision(u64::MAX - 6, token));
        assert!(first_miss_for_theme_revision(u64::MAX - 7, "test.another-token"));
    }

    #[test]
    fn short_reference_paths_stay_inline_and_spilled_cycles_keep_full_names() {
        let mut context = ResolutionContext::default();
        assert!(context.enter("--accent"));
        assert!(context.enter("--base"));
        assert!(!context.stack.spilled());
        assert!(context.stack.iter().all(|name| !name.is_heap_allocated()));

        let long = "--component-background-color-override";
        assert!(context.enter(long));
        assert!(!context.enter("--base"));
        assert!(!context.enter("--base"));
        assert_eq!(
            context.take_cycle_messages().collect::<Vec<_>>(),
            [format!(
                "cyclic CSS custom-property reference: --base -> {long} -> --base"
            )]
        );
        context.leave(long);
        context.leave("--base");
        context.leave("--accent");
        assert!(context.enter("--base"));
    }
}
