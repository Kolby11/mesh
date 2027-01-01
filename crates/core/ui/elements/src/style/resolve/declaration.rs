use super::attrs::StyleNodeAttrs;
use super::cache::{CachedThemeTokenValue, VariableSink};
use super::index::*;
use super::literal::{LiteralCache, LiteralProperty, TypedLiteralOperation, apply_typed_literal};
use super::matching::*;
use super::value::split_reference;
use super::{ResolutionContext, StyleResolver};
use crate::style::parse::*;
use crate::style::*;
use mesh_core_component::style::{Declaration, Selector, StyleValue};
use mesh_core_theme::TokenValue;
use std::sync::Arc;

struct ContextualStyleResolver<'a, 'b> {
    resolver: &'a StyleResolver<'b>,
    context: &'a mut ResolutionContext,
}

impl<'a, 'b> ContextualStyleResolver<'a, 'b> {
    fn resolve_color_value_with_variables(
        &mut self,
        value: &StyleValue,
        variables: &StyleVariables,
    ) -> ColorValue {
        self.resolver
            .resolve_color_value_with_variables_context(value, variables, self.context)
    }

    fn resolve_number_with_variables(
        &mut self,
        value: &StyleValue,
        variables: &StyleVariables,
    ) -> f32 {
        self.resolver
            .resolve_number_with_variables_context(value, variables, self.context)
    }

    fn resolve_value_with_variables(
        &mut self,
        value: &StyleValue,
        variables: &StyleVariables,
    ) -> String {
        self.resolver
            .resolve_value_with_variables_mode_context(value, variables, false, self.context)
            .unwrap_or_default()
    }

    fn resolve_value_with_variables_mode(
        &mut self,
        value: &StyleValue,
        variables: &StyleVariables,
        strict_animation_tokens: bool,
    ) -> String {
        self.resolver
            .resolve_value_with_variables_mode_context(
                value,
                variables,
                strict_animation_tokens,
                self.context,
            )
            .unwrap_or_default()
    }

    fn resolve_animation_shorthand(
        &mut self,
        value: &StyleValue,
        variables: &StyleVariables,
    ) -> String {
        self.resolver
            .resolve_animation_shorthand(value, variables, self.context)
    }

    fn with_resolved_str<R>(
        &mut self,
        value: &StyleValue,
        variables: &StyleVariables,
        read: impl FnOnce(&str) -> R,
    ) -> R {
        self.resolver
            .with_resolved_str_context(value, variables, self.context, read)
    }

    fn resolve_font_family_reference(&self, family: &str) -> String {
        self.resolver.resolve_font_family_reference(family)
    }
}

macro_rules! css_property_table {
    (
        fn $apply:ident(
            $style:ident: &mut ComputedStyle,
            $property:ident: &str,
            $value:ident: &StyleValue,
            $resolver:ident: &StyleResolver,
            $variables:ident: &StyleVariables,
            $context:ident: &mut ResolutionContext,
        ) { $($arms:tt)* }
    ) => {
        css_property_table! {
            @parse
            [$apply, $style, $property, $value, $resolver, $variables, $context]
            []
            []
            $($arms)*
        }
    };
    (
        @parse $signature:tt
        [$($names:expr,)*]
        [$($parsed:tt)*]
        $first:literal $(| $alias:literal)* => $body:block $(,)?
        $($rest:tt)*
    ) => {
        css_property_table! {
            @parse $signature
            [$($names,)* $first, $($alias,)*]
            [$($parsed)* $first $(| $alias)* => $body,]
            $($rest)*
        }
    };
    (
        @parse $signature:tt
        [$($names:expr,)*]
        [$($parsed:tt)*]
        $first:literal $(| $alias:literal)* => $body:expr,
        $($rest:tt)*
    ) => {
        css_property_table! {
            @parse $signature
            [$($names,)* $first, $($alias,)*]
            [$($parsed)* $first $(| $alias)* => $body,]
            $($rest)*
        }
    };
    (
        @parse
        [$apply:ident, $style:ident, $property:ident, $value:ident, $resolver:ident, $variables:ident, $context:ident]
        [$($names:expr,)*]
        [$($parsed:tt)*]
    ) => {
        pub(super) const LOWERED_CSS_PROPERTIES: &[&str] = &[$($names,)*];

        pub(super) fn $apply(
            $style: &mut ComputedStyle,
            $property: &str,
            $value: &StyleValue,
            $resolver: &StyleResolver,
            $variables: &StyleVariables,
            $context: &mut ResolutionContext,
        ) -> bool {
            let mut $resolver = ContextualStyleResolver {
                resolver: $resolver,
                context: $context,
            };
            if has_dynamic_style_references($value)
                && $resolver
                    .resolver
                    .resolve_value_with_variables_mode_context(
                        $value,
                        $variables,
                        false,
                        $resolver.context,
                    )
                    .is_err()
            {
                return false;
            }
            // `inherit` has no dedicated color/font parsing — it is not a
            // real value, it means "don't set this explicitly, let the
            // normal parent-to-child inheritance pass fill it in". Treating
            // it as an unresolved literal color/number would silently
            // collapse it to transparent/0 and mark the property explicit,
            // permanently blocking real inheritance (including on :hover).
            if matches!($value, StyleValue::Literal(v) if v.trim() == "inherit")
                && matches!(
                    $property,
                    "color" | "font-family" | "font-size" | "font-weight" | "line-height"
                )
            {
                // An earlier rule may have marked `color` explicit.
                if $property == "color" {
                    $style.current_color.color = true;
                }
                return false;
            }
            match $property {
                $($parsed)*
                _ => tracing::warn!("unsupported CSS property '{}'", $property),
            }
            true
        }
    };
}

/// Whether [`unsupported_value_message`] checks this property's value.
pub(super) fn has_value_check(property: &str) -> bool {
    matches!(
        property,
        "background-image" | "mask-image" | "color-interpolation-method"
    )
}

/// The diagnostic for a resolved value that cannot be applied; the
/// declaration is then ignored. `None` when the value is supported.
pub(super) fn unsupported_value_message(property: &str, resolved: &str) -> Option<String> {
    match property {
        "background-image" if !is_supported_background_image(resolved) => {
            Some(format!("unsupported background-image '{resolved}'"))
        }
        "color-interpolation-method" if ColorInterpolation::from_css(resolved).is_none() => {
            Some(format!(
                "unsupported color-interpolation-method '{resolved}'; use auto, in srgb, in oklab or in oklch [shorter|longer|increasing|decreasing hue]"
            ))
        }
        "mask-image" if parse_mask_image(resolved).is_none() => Some(format!(
            "unsupported mask-image '{resolved}'; use none, linear-gradient() or radial-gradient()"
        )),
        _ => None,
    }
}

pub(crate) fn lowered_css_properties() -> &'static [&'static str] {
    LOWERED_CSS_PROPERTIES
}

impl<'a> StyleResolver<'a> {
    pub fn apply_declarations_with_diagnostics(
        &self,
        style: &mut ComputedStyle,
        declarations: &[mesh_core_component::style::Declaration],
        selector: Option<&str>,
    ) -> Vec<StyleDiagnostic> {
        self.apply_declarations_with_diagnostics_and_variables(
            style,
            declarations,
            selector,
            &StyleVariables::default(),
        )
    }

    pub fn apply_declarations_with_diagnostics_and_variables(
        &self,
        style: &mut ComputedStyle,
        declarations: &[mesh_core_component::style::Declaration],
        selector: Option<&str>,
        inherited_variables: &StyleVariables,
    ) -> Vec<StyleDiagnostic> {
        style.rescale_text(1.0);
        style.rescale_lengths(1.0);
        let mut diagnostics = Vec::new();
        let mut variables = inherited_variables.clone();

        for decl in declarations {
            self.apply_declaration_with_diagnostics(
                style,
                decl,
                selector.map(str::to_string),
                &mut diagnostics,
                &mut variables,
            );
        }

        style.rescale_lengths(self.theme.ui_scale());
        style.rescale_text(self.theme.text_scale());
        diagnostics
    }

    pub(super) fn apply_theme_component_defaults(
        &self,
        style: &mut ComputedStyle,
        tag: &str,
        module_id: Option<&str>,
        mut diagnostics: Option<&mut Vec<StyleDiagnostic>>,
        variables: &mut StyleVariables,
    ) {
        if let Some(defaults) = self.theme.component_defaults("base") {
            self.apply_theme_defaults_map(style, "base", defaults, &mut diagnostics, variables);
        }
        if let Some(defaults) = self.theme.component_defaults(tag) {
            self.apply_theme_defaults_map(style, tag, defaults, &mut diagnostics, variables);
        }
        if let Some(module_id) = module_id {
            self.seed_module_theme_variables(module_id, variables);
            if let Some(defaults) = self.theme.module_component_defaults(module_id, "base") {
                self.apply_theme_defaults_map(style, "base", defaults, &mut diagnostics, variables);
            }
            if let Some(defaults) = self.theme.module_component_defaults(module_id, tag) {
                self.apply_theme_defaults_map(style, tag, defaults, &mut diagnostics, variables);
            }
        }
    }

    pub(super) fn seed_module_theme_variables(
        &self,
        module_id: &str,
        variables: &mut StyleVariables,
    ) {
        let Some(module) = self.theme.modules().get(module_id) else {
            return;
        };
        let mut cache = self.module_variable_cache.borrow_mut();
        let entries = cache.entry(module_id.to_owned()).or_insert_with(|| {
            module
                .tokens
                .iter()
                .map(|(name, value)| {
                    (
                        format!("--{}", name.replace('.', "-")),
                        StyleValue::Literal(match value {
                            TokenValue::String(value) => value.clone(),
                            TokenValue::Number(value) => format!("{value}"),
                            TokenValue::Bool(value) => format!("{value}"),
                        }),
                    )
                })
                .collect()
        });
        for (key, value) in entries {
            variables
                .entry(key.clone())
                .or_insert_with(|| value.clone());
        }
    }

    /// The theme's own selector rules that match `attrs`, in cascade order.
    pub(super) fn matched_theme_rules(&self, attrs: &StyleNodeAttrs) -> Vec<MatchedThemeRule<'a>> {
        let theme: &'a mesh_core_theme::Theme = self.theme;
        let module = attrs
            .module_id
            .and_then(|id| theme.modules().get_key_value(id))
            .map(|(id, module)| (module.rules.as_slice(), id.as_str()));
        let mut matched = Vec::new();
        for (rules, scope) in [(theme.style_rules(), "global")].into_iter().chain(module) {
            for (index, rule) in rules.iter().enumerate() {
                if selector_matches_attrs(&rule.selector, attrs) {
                    matched.push(MatchedThemeRule {
                        scope,
                        index,
                        declarations: self.theme_rule_declarations(rule),
                    });
                }
            }
        }
        matched
    }

    fn theme_rule_declarations(
        &self,
        rule: &'a mesh_core_theme::ThemeStyleRule,
    ) -> Arc<[IndexedDeclaration]> {
        Arc::clone(
            self.theme_rule_declarations
                .borrow_mut()
                .entry(std::ptr::from_ref(rule))
                .or_insert_with(|| {
                    indexed_theme_defaults(self.theme.revision(), &rule.declarations)
                }),
        )
    }

    pub(super) fn apply_theme_style_rules(
        &self,
        style: &mut ComputedStyle,
        matched: &[MatchedThemeRule<'_>],
        diagnostics: &mut Option<&mut Vec<StyleDiagnostic>>,
        variables: &mut impl VariableSink,
        pass: DeclarationPass,
        explicit_properties: &mut StylePropertyMask,
    ) {
        for rule in matched {
            let selector = diagnostics
                .is_some()
                .then(|| format!("@theme:{}:rule:{}", rule.scope, rule.index));
            for declaration in rule
                .declarations
                .iter()
                .filter(|declaration| pass.includes(declaration))
            {
                let diagnostic_sink = diagnostics
                    .as_mut()
                    .zip(selector.as_deref())
                    .map(|(diagnostics, selector)| (selector, &mut **diagnostics));
                self.apply_indexed_declaration_with_mask(
                    style,
                    declaration,
                    diagnostic_sink,
                    variables,
                    Some(&mut *explicit_properties),
                );
            }
        }
    }

    pub(super) fn apply_theme_defaults_map(
        &self,
        style: &mut ComputedStyle,
        component_name: &str,
        defaults: &mesh_core_theme::ComponentDefaults,
        diagnostics: &mut Option<&mut Vec<StyleDiagnostic>>,
        variables: &mut StyleVariables,
    ) {
        let selector = diagnostics
            .as_ref()
            .map(|_| format!("@theme:{component_name}"));
        let declarations = indexed_theme_defaults(self.theme.revision(), defaults);
        for declaration in declarations.iter() {
            let diagnostic_sink = diagnostics.as_mut().and_then(|diagnostics| {
                selector
                    .as_deref()
                    .map(|selector| (selector, &mut **diagnostics))
            });
            self.apply_indexed_declaration(style, &declaration, diagnostic_sink, variables);
        }
    }

    #[cfg(test)]
    pub(super) fn apply_declaration_no_diagnostics(
        &self,
        style: &mut ComputedStyle,
        decl: &Declaration,
        variables: &mut StyleVariables,
    ) {
        self.apply_property_value_no_diagnostics(style, &decl.property, &decl.value, variables);
    }

    pub(super) fn apply_indexed_declaration(
        &self,
        style: &mut ComputedStyle,
        decl: &IndexedDeclaration,
        diagnostics: Option<(&str, &mut Vec<StyleDiagnostic>)>,
        variables: &mut impl VariableSink,
    ) {
        self.apply_indexed_declaration_with_mask(style, decl, diagnostics, variables, None);
    }

    fn indexed_literal(
        &self,
        decl: &IndexedDeclaration,
        property: Option<LiteralProperty>,
        variables: &StyleVariables,
    ) -> Option<TypedLiteralOperation> {
        if let LiteralCache::Static(operation) = &decl.literal {
            return Some(*operation);
        }
        let property = property?;
        let StyleValue::Var(reference) = &decl.value else {
            return None;
        };
        let (reference, fallback) = split_reference(reference);
        let reference = reference.trim();
        // Node/prop overrides must be ruled out before reusing a theme assignment.
        if fallback.is_some() || self.lookup_variable(variables, reference).is_some() {
            return None;
        }
        let revision = self.theme.revision();
        if let Some((cached_revision, operation)) = decl.literal.theme_operation()
            && cached_revision == revision
        {
            return Some(operation);
        }
        let operation = match self.cached_theme_token_value(reference) {
            CachedThemeTokenValue::String(value) => property.lower(&value),
            CachedThemeTokenValue::Number(value) => property.lower_number(value),
            CachedThemeTokenValue::Bool(value) => {
                property.lower(if value { "true" } else { "false" })
            }
            CachedThemeTokenValue::Missing | CachedThemeTokenValue::Error(_) => None,
        }?;
        decl.literal.cache_theme(revision, operation);
        Some(operation)
    }

    pub(super) fn apply_indexed_declaration_with_mask(
        &self,
        style: &mut ComputedStyle,
        decl: &IndexedDeclaration,
        mut diagnostics: Option<(&str, &mut Vec<StyleDiagnostic>)>,
        variables: &mut impl VariableSink,
        mut explicit_properties: Option<&mut StylePropertyMask>,
    ) {
        if let IndexedProperty::Custom(property) = &decl.property {
            variables.insert_variable(property, &decl.value);
            return;
        }
        let variables = variables.variables();
        match &decl.property {
            IndexedProperty::Custom(_) => {}
            IndexedProperty::StaticDiagnostic { property, message } => {
                self.report_indexed_diagnostic(&mut diagnostics, property, message.clone());
            }
            IndexedProperty::Lowered {
                name,
                strict_animation,
                checks_value,
                literal_property,
            } => {
                let mut context = ResolutionContext::default();
                if let Some(literal) = self.indexed_literal(decl, *literal_property, variables) {
                    apply_typed_literal(style, literal);
                    style.explicit_properties.mark_property(name);
                    if let Some(explicit_properties) = explicit_properties.as_deref_mut() {
                        explicit_properties.mark_property(name);
                    }
                    return;
                }
                if let StyleValue::Var(variable_name) = &decl.value
                    && !*strict_animation
                    && {
                        let (name, fallback) = split_reference(variable_name);
                        fallback.is_none() && !variables.contains_key(name.trim())
                    }
                {
                    let (variable_name, _) = split_reference(variable_name);
                    let variable_name = variable_name.trim();
                    if let Some(error) = self.cached_theme_token_error(variable_name) {
                        self.report_indexed_diagnostic(&mut diagnostics, name, error);
                    } else if self.cached_theme_token_value(variable_name).is_missing() {
                        self.report_indexed_diagnostic(
                            &mut diagnostics,
                            name,
                            format!(
                                "unsupported CSS variable reference '{variable_name}' for property '{name}'"
                            ),
                        );
                    }
                }
                if *strict_animation
                    && let Err(token_name) = self.validate_animation_value_with_variables_context(
                        &decl.value,
                        variables,
                        &mut context,
                    )
                {
                    self.report_indexed_cycles(&mut diagnostics, name, &mut context);
                    self.report_indexed_diagnostic(
                        &mut diagnostics,
                        name,
                        format!("unresolved animation token reference '{token_name}'"),
                    );
                    return;
                }
                if *checks_value {
                    let resolved = self
                        .resolve_value_with_variables_mode_context(
                            &decl.value,
                            variables,
                            false,
                            &mut context,
                        )
                        .unwrap_or_default();
                    if let Some(message) = unsupported_value_message(name, &resolved) {
                        self.report_indexed_cycles(&mut diagnostics, name, &mut context);
                        self.report_indexed_diagnostic(&mut diagnostics, name, message);
                        return;
                    }
                }
                let applied = apply_declaration_with_context(
                    style,
                    name,
                    &decl.value,
                    self,
                    variables,
                    &mut context,
                );
                if applied {
                    style.explicit_properties.mark_property(name);
                    if let Some(explicit_properties) = explicit_properties.as_deref_mut() {
                        explicit_properties.mark_property(name);
                    }
                }
                self.report_indexed_cycles(&mut diagnostics, name, &mut context);
            }
        }
    }

    fn report_indexed_diagnostic(
        &self,
        diagnostics: &mut Option<(&str, &mut Vec<StyleDiagnostic>)>,
        property: &str,
        message: String,
    ) {
        self.note_animation_diagnostic(property, &message);
        if let Some((selector, diagnostics)) = diagnostics.as_mut() {
            diagnostics.push(StyleDiagnostic {
                property: property.to_owned(),
                selector: Some((*selector).to_string()),
                message,
            });
        }
    }

    fn report_indexed_cycles(
        &self,
        diagnostics: &mut Option<(&str, &mut Vec<StyleDiagnostic>)>,
        property: &str,
        context: &mut ResolutionContext,
    ) {
        for message in context.take_cycle_messages() {
            self.report_indexed_diagnostic(diagnostics, property, message);
        }
    }

    #[cfg(test)]
    pub(super) fn apply_property_value_no_diagnostics(
        &self,
        style: &mut ComputedStyle,
        property: &str,
        value: &StyleValue,
        variables: &mut StyleVariables,
    ) {
        let mut context = ResolutionContext::default();
        if property.starts_with("--") {
            variables.insert(property.to_string(), value.clone());
            return;
        }
        if let Some(status) = style_profile_status(property)
            && !matches!(status, StyleProfileStatus::Implemented)
        {
            return;
        }
        if !is_supported_css_property(property) {
            return;
        }
        if contains_deprecated_token_reference(value) {
            return;
        }
        if is_strict_animation_property(property)
            && self
                .validate_animation_value_with_variables_context(value, variables, &mut context)
                .is_err()
        {
            return;
        }
        if has_value_check(property) {
            let resolved = self
                .resolve_value_with_variables_mode_context(value, variables, false, &mut context)
                .unwrap_or_default();
            if unsupported_value_message(property, &resolved).is_some() {
                return;
            }
        }
        if apply_declaration_with_context(style, property, value, self, variables, &mut context) {
            style.explicit_properties.mark_property(property);
        }
    }

    pub(super) fn apply_declaration_with_diagnostics(
        &self,
        style: &mut ComputedStyle,
        decl: &Declaration,
        selector: Option<String>,
        diagnostics: &mut Vec<StyleDiagnostic>,
        variables: &mut StyleVariables,
    ) {
        if decl.property.starts_with("--") {
            variables.insert(decl.property.clone(), decl.value.clone());
            return;
        }
        if let Some(status) = style_profile_status(&decl.property) {
            match status {
                StyleProfileStatus::Implemented => {}
                StyleProfileStatus::DiagnosticOnly => {
                    diagnostics.push(StyleDiagnostic {
                        property: decl.property.clone(),
                        selector,
                        message: format!(
                            "diagnostic-only CSS property '{}' is accepted by the parser but not lowered into ComputedStyle",
                            decl.property
                        ),
                    });
                    return;
                }
                StyleProfileStatus::Deferred => {
                    diagnostics.push(StyleDiagnostic {
                        property: decl.property.clone(),
                        selector,
                        message: format!(
                            "deferred CSS property '{}' is accepted by the parser but not lowered in the current painter profile",
                            decl.property
                        ),
                    });
                    return;
                }
                StyleProfileStatus::OutOfScope => {
                    diagnostics.push(StyleDiagnostic {
                        property: decl.property.clone(),
                        selector,
                        message: format!(
                            "unsupported CSS property '{}' is out-of-scope for the MESH shell CSS profile",
                            decl.property
                        ),
                    });
                    return;
                }
            }
        }
        if !is_supported_css_property(&decl.property) {
            diagnostics.push(StyleDiagnostic {
                property: decl.property.clone(),
                selector,
                message: format!("unsupported CSS property '{}'", decl.property),
            });
            return;
        }
        if contains_deprecated_token_reference(&decl.value) {
            diagnostics.push(StyleDiagnostic {
                property: decl.property.clone(),
                selector: selector.clone(),
                message: "deprecated token() references are not supported; use var(--...)"
                    .to_string(),
            });
            return;
        }
        let mut context = ResolutionContext::default();
        if let StyleValue::Var(name) = &decl.value
            && !is_strict_animation_property(&decl.property)
            && {
                let (name, fallback) = split_reference(name);
                fallback.is_none() && !variables.contains_key(name.trim())
            }
        {
            let (name, _) = split_reference(name);
            let name = name.trim();
            let message = self.cached_theme_token_error(name).or_else(|| {
                self.cached_theme_token_value(name).is_missing().then(|| {
                    format!(
                        "unsupported CSS variable reference '{name}' for property '{}'",
                        decl.property
                    )
                })
            });
            if let Some(message) = message {
                diagnostics.push(StyleDiagnostic {
                    property: decl.property.clone(),
                    selector: selector.clone(),
                    message,
                });
            }
        }
        if is_strict_animation_property(&decl.property)
            && let Err(token_name) = self.validate_animation_value_with_variables_context(
                &decl.value,
                variables,
                &mut context,
            )
        {
            push_cycle_diagnostics(
                diagnostics,
                &decl.property,
                selector.as_deref(),
                &mut context,
            );
            diagnostics.push(StyleDiagnostic {
                property: decl.property.clone(),
                selector,
                message: format!("unresolved animation token reference '{token_name}'"),
            });
            return;
        }
        if has_value_check(&decl.property) {
            let resolved = self
                .resolve_value_with_variables_mode_context(
                    &decl.value,
                    variables,
                    false,
                    &mut context,
                )
                .unwrap_or_default();
            if let Some(message) = unsupported_value_message(&decl.property, &resolved) {
                push_cycle_diagnostics(
                    diagnostics,
                    &decl.property,
                    selector.as_deref(),
                    &mut context,
                );
                diagnostics.push(StyleDiagnostic {
                    property: decl.property.clone(),
                    selector,
                    message,
                });
                return;
            }
        }
        let applied = apply_declaration_with_context(
            style,
            &decl.property,
            &decl.value,
            self,
            variables,
            &mut context,
        );
        if applied {
            style.explicit_properties.mark_property(&decl.property);
        }
        push_cycle_diagnostics(
            diagnostics,
            &decl.property,
            selector.as_deref(),
            &mut context,
        );
    }
}

fn push_cycle_diagnostics(
    diagnostics: &mut Vec<StyleDiagnostic>,
    property: &str,
    selector: Option<&str>,
    context: &mut ResolutionContext,
) {
    for message in context.take_cycle_messages() {
        diagnostics.push(StyleDiagnostic {
            property: property.to_owned(),
            selector: selector.map(str::to_owned),
            message,
        });
    }
}

#[cfg(test)]
pub(super) fn apply_declaration(
    style: &mut ComputedStyle,
    property: &str,
    value: &StyleValue,
    resolver: &StyleResolver,
    variables: &StyleVariables,
) {
    let mut context = ResolutionContext::default();
    if apply_declaration_with_context(style, property, value, resolver, variables, &mut context) {
        style.explicit_properties.mark_property(property);
    }
}

fn has_dynamic_style_references(value: &StyleValue) -> bool {
    match value {
        StyleValue::Literal(value) => references_style_function(value),
        StyleValue::Var(_) | StyleValue::Prop(_) => true,
    }
}

css_property_table! {
fn apply_declaration_with_context(
    style: &mut ComputedStyle,
    property: &str,
        value: &StyleValue,
        resolver: &StyleResolver,
        variables: &StyleVariables,
        context: &mut ResolutionContext,
) {
        "background" => {
            resolver.with_resolved_str(value, variables, |resolved| {
                if let Some(color) = parse_color_value(resolved) {
                    style.set_background_shorthand_paint((BackgroundPaint::None, 0));
                    style.set_background_color(color);
                } else {
                    style.set_background_shorthand_paint(
                        parse_background_image_with_current_color(resolved),
                    );
                    style.set_background_color(ColorValue::TRANSPARENT);
                }
            });
        }
        "background-color" => {
            style.set_background_color(
                resolver.resolve_color_value_with_variables(value, variables),
            )
        }
        "color" => {
            match resolver.resolve_color_value_with_variables(value, variables) {
                ColorValue::Color(color) => {
                    style.color = color;
                    style.current_color.color = false;
                }
                // `currentColor` in `color` is the inherited color, which
                // inheritance writes once the parent is known.
                ColorValue::Current => style.current_color.color = true,
            }
            style.resolve_current_color();
        }
        "border" => resolver.with_resolved_str(value, variables, |resolved| {
            apply_border_shorthand(style, resolved)
        }),
        "border-top" | "border-right" | "border-bottom" | "border-left" => {
            if let Some(side) = BorderSide::from_shorthand(property) {
                resolver.with_resolved_str(value, variables, |resolved| {
                    apply_border_side_shorthand(style, side, resolved)
                })
            }
        }
        "border-color" => {
            style.set_border_colors(resolver.with_resolved_str(value, variables, parse_border_colors))
        }
        "border-top-color" | "border-right-color" | "border-bottom-color"
        | "border-left-color" => {
            if let Some(side) = BorderSide::from_color_property(property) {
                style.set_border_side_color(
                    side,
                    resolver.resolve_color_value_with_variables(value, variables),
                );
            }
        }
        "font" => apply_font_shorthand(
            style,
            &resolver.resolve_value_with_variables(value, variables),
        ),
        "font-size" => style.font_size = resolver.resolve_number_with_variables(value, variables),
        "font-weight" => {
            style.font_weight = resolver.resolve_number_with_variables(value, variables) as u16
        }
        "font-family" => {
            let family = resolver.resolve_value_with_variables(value, variables);
            style.font_family = resolver.resolve_font_family_reference(&family).into();
        }
        "font-style" => {
            style.font_style = resolver.with_resolved_str(value, variables, |resolved| match resolved {
                "italic" | "oblique" => FontStyle::Italic,
                _ => FontStyle::Normal,
            });
        }
        "letter-spacing" => style.set_letter_spacing(
            resolver.with_resolved_str(value, variables, parse_letter_spacing),
        ),
        "font-size-adjust" => {
            style.font_size_adjust =
                resolver.with_resolved_str(value, variables, parse_font_size_adjust);
            style.resolve_font_lengths();
        }
        "text-transform" => {
            style.text_transform =
                resolver.with_resolved_str(value, variables, TextTransform::parse);
        }
        "font-feature-settings" => {
            style.font_feature_settings = resolver.with_resolved_str(value, variables, |resolved| {
                Arc::from(parse_font_feature_settings(resolved))
            });
        }
        "text-overflow" => {
            style.text_overflow = resolver.with_resolved_str(value, variables, |resolved| match resolved {
                "ellipsis" => TextOverflow::Ellipsis,
                _ => TextOverflow::Clip,
            });
        }
        "line-clamp" | "-webkit-line-clamp" => {
            style.line_clamp = resolver.with_resolved_str(value, variables, |resolved| {
                resolved.trim().parse::<u32>().ok().filter(|lines| *lines > 0)
            });
        }
        "white-space" => {
            style.white_space = resolver.with_resolved_str(value, variables, |resolved| match resolved {
                "nowrap" => WhiteSpace::Nowrap,
                _ => WhiteSpace::Normal,
            });
        }
        "line-height" => {
            style.line_height = resolver.resolve_number_with_variables(value, variables)
        }
        "padding" => {
            style.padding = resolver
                .with_resolved_str(value, variables, |resolved| parse_edges_shorthand(resolved))
        }
        "padding-top" => {
            style.padding.top = resolver.resolve_number_with_variables(value, variables)
        }
        "padding-right" => {
            style.padding.right = resolver.resolve_number_with_variables(value, variables)
        }
        "padding-bottom" => {
            style.padding.bottom = resolver.resolve_number_with_variables(value, variables)
        }
        "padding-left" => {
            style.padding.left = resolver.resolve_number_with_variables(value, variables)
        }
        "padding-x" | "padding-inline" => {
            let v = resolver.resolve_number_with_variables(value, variables);
            style.padding.left = v;
            style.padding.right = v;
        }
        "padding-y" | "padding-block" => {
            let v = resolver.resolve_number_with_variables(value, variables);
            style.padding.top = v;
            style.padding.bottom = v;
        }
        "margin" => {
            style.margin = resolver
                .with_resolved_str(value, variables, |resolved| parse_edges_shorthand(resolved))
        }
        "margin-top" => style.margin.top = resolver.resolve_number_with_variables(value, variables),
        "margin-right" => {
            style.margin.right = resolver.resolve_number_with_variables(value, variables)
        }
        "margin-bottom" => {
            style.margin.bottom = resolver.resolve_number_with_variables(value, variables)
        }
        "margin-left" => {
            style.margin.left = resolver.resolve_number_with_variables(value, variables)
        }
        "margin-x" | "margin-inline" => {
            let v = resolver.resolve_number_with_variables(value, variables);
            style.margin.left = v;
            style.margin.right = v;
        }
        "margin-y" | "margin-block" => {
            let v = resolver.resolve_number_with_variables(value, variables);
            style.margin.top = v;
            style.margin.bottom = v;
        }
        "open-origin" => {
            style.open_origin = resolver.with_resolved_str(value, variables, |resolved| {
                OpenOrigin::from_css(resolved).unwrap_or_default()
            });
        }
        "exclusive-zone" => {
            style.surface_exclusive_zone = resolver.with_resolved_str(value, variables, |resolved| {
                SurfaceExclusiveZone::from_css(resolved).unwrap_or_default()
            });
        }
        "gap" => {
            let (row, column) = resolver.with_resolved_str(value, variables, parse_gap_shorthand);
            style.set_gap(row, column);
        }
        "column-gap" | "gap-x" => {
            style.set_column_gap(resolver.with_resolved_str(value, variables, parse_gap_length))
        }
        "row-gap" => {
            style.set_row_gap(resolver.with_resolved_str(value, variables, parse_gap_length))
        }
        "border-radius" => {
            style.border_radius = resolver
                .with_resolved_str(value, variables, |resolved| parse_corners_shorthand(resolved))
        }
        "corner-shape" => {
            style.corner_shape =
                resolver.with_resolved_str(value, variables, CornerShapes::from_css)
        }
        "corner-top-left-shape" => {
            style.corner_shape.top_left =
                resolver.with_resolved_str(value, variables, CornerShape::from_css)
        }
        "corner-top-right-shape" => {
            style.corner_shape.top_right =
                resolver.with_resolved_str(value, variables, CornerShape::from_css)
        }
        "corner-bottom-right-shape" => {
            style.corner_shape.bottom_right =
                resolver.with_resolved_str(value, variables, CornerShape::from_css)
        }
        "corner-bottom-left-shape" => {
            style.corner_shape.bottom_left =
                resolver.with_resolved_str(value, variables, CornerShape::from_css)
        }
        "border-top-left-radius" => {
            style.border_radius.top_left = resolver.resolve_number_with_variables(value, variables)
        }
        "border-top-right-radius" => {
            style.border_radius.top_right = resolver.resolve_number_with_variables(value, variables)
        }
        "border-bottom-right-radius" => {
            style.border_radius.bottom_right =
                resolver.resolve_number_with_variables(value, variables)
        }
        "border-bottom-left-radius" => {
            style.border_radius.bottom_left =
                resolver.resolve_number_with_variables(value, variables)
        }
        "border-width" => {
            style.border_width = resolver
                .with_resolved_str(value, variables, |resolved| parse_edges_shorthand(resolved))
        }
        "border-top-width" => {
            style.border_width.top = resolver.resolve_number_with_variables(value, variables)
        }
        "border-right-width" => {
            style.border_width.right = resolver.resolve_number_with_variables(value, variables)
        }
        "border-bottom-width" => {
            style.border_width.bottom = resolver.resolve_number_with_variables(value, variables)
        }
        "border-left-width" => {
            style.border_width.left = resolver.resolve_number_with_variables(value, variables)
        }
        "opacity" => style.opacity = resolver.resolve_number_with_variables(value, variables),
        "transform" => {
            style.transform =
                resolver.with_resolved_str(value, variables, |resolved| parse_transform(resolved))
        }
        "outline" => resolver.with_resolved_str(value, variables, |resolved| {
            apply_outline_shorthand(style, resolved)
        }),
        "outline-width" => {
            style.outline.width = resolver
                .resolve_number_with_variables(value, variables)
                .max(0.0)
        }
        "outline-offset" => {
            style.outline.offset = resolver.resolve_number_with_variables(value, variables)
        }
        "outline-color" => {
            style.set_outline_color(resolver.with_resolved_str(value, variables, parse_outline_color))
        }
        "outline-style" => resolver.with_resolved_str(value, variables, |resolved| {
            apply_outline_style(style, resolved)
        }),
        "scroll-margin" => {
            style.scroll_margin = resolver
                .with_resolved_str(value, variables, |resolved| parse_edges_shorthand(resolved))
        }
        "scroll-margin-top" | "scroll-margin-right" | "scroll-margin-bottom"
            | "scroll-margin-left" => {
            let length = resolver.resolve_number_with_variables(value, variables);
            let margin = &mut style.scroll_margin;
            *match property {
                "scroll-margin-top" => &mut margin.top,
                "scroll-margin-right" => &mut margin.right,
                "scroll-margin-bottom" => &mut margin.bottom,
                _ => &mut margin.left,
            } = length;
        }
        "box-shadow" => {
            let (mut shadows, current) =
                resolver.with_resolved_str(value, variables, parse_box_shadows_with_current_color);
            style.box_shadow = if shadows.is_empty() { BoxShadow::NONE } else { shadows.remove(0) };
            style.additional_box_shadows = shadows;
            style.current_color.box_shadows = current;
            style.resolve_current_color();
        }
        "text-shadow" => {
            let shadows = resolver.with_resolved_str(value, variables, parse_text_shadows);
            style.text_shadows = shadows.into();
            style.resolve_current_color();
        }
        "background-image" => {
            style.set_background_paint(resolver.with_resolved_str(
                value,
                variables,
                parse_background_image_with_current_color,
            ));
        }
        "background-size" => {
            if let Some(size) = resolver.with_resolved_str(value, variables, BackgroundSize::from_css) {
                style.background_size = size;
            }
        }
        "background-repeat" => {
            if let Some(repeat) =
                resolver.with_resolved_str(value, variables, BackgroundRepeat::from_css)
            {
                style.background_repeat = repeat;
            }
        }
        "border-style" => {
            if let Some(border_style) = resolver.with_resolved_str(value, variables, parse_border_style) {
                style.border_style = border_style;
            }
        }
        "object-fit" => {
            if let Some(object_fit) = resolver.with_resolved_str(value, variables, parse_object_fit) {
                style.object_fit = object_fit;
            }
        }
        "filter" => {
            style.filter =
                resolver.with_resolved_str(value, variables, |resolved| parse_filter(resolved))
        }
        "backdrop-filter" => {
            style.backdrop_filter = resolver
                .with_resolved_str(value, variables, |resolved| parse_backdrop_filter(resolved))
        }
        "mask-image" => {
            style.mask_image = resolver
                .with_resolved_str(value, variables, parse_mask_image)
                .flatten()
                .map(Arc::new);
        }
        "scroll-fade" => {
            style.scroll_fade = resolver.with_resolved_str(value, variables, |resolved| {
                match resolved.trim() {
                    "none" => 0.0,
                    resolved => parse_px(resolved).max(0.0),
                }
            });
        }
        "color-interpolation-method" => {
            if let Some(method) =
                resolver.with_resolved_str(value, variables, ColorInterpolation::from_css)
            {
                style.color_interpolation = method;
            }
        }
        "transition-duration" => {
            resolver.with_resolved_str(value, variables, |resolved| {
                apply_transition_duration_longhand(style, resolved)
            })
        }
        "transition-delay" => {
            resolver.with_resolved_str(value, variables, |resolved| {
                apply_transition_delay_longhand(style, resolved)
            })
        }
        "transition-timing-function" => {
            resolver.with_resolved_str(value, variables, |resolved| {
                apply_transition_timing_function_longhand(style, resolved)
            })
        }
        "transition-property" => {
            resolver.with_resolved_str(value, variables, |resolved| {
                apply_transition_property_longhand(style, resolved)
            })
        }
        "transition" => {
            let resolved = resolver.resolve_value_with_variables(value, variables);
            apply_transition_shorthand(style, &resolved);
        }
        "animation-name" => {
            first_animation_mut(&mut style.animations).name =
                resolver.with_resolved_str(value, variables, |resolved| {
                    parse_animation_name(first_comma_item(resolved))
                })
        }
        "animation-duration" => {
            first_animation_mut(&mut style.animations).duration_ms =
                resolver.with_resolved_str(value, variables, |resolved| parse_first_time_ms(resolved))
        }
        "animation-delay" => {
            first_animation_mut(&mut style.animations).delay_ms =
                resolver.with_resolved_str(value, variables, |resolved| parse_first_time_ms(resolved))
        }
        "animation-timing-function" => {
            first_animation_mut(&mut style.animations).easing =
                resolver.with_resolved_str(value, variables, |resolved| {
                    parse_easing_keyword(first_comma_item(resolved))
                })
        }
        "animation-iteration-count" => {
            first_animation_mut(&mut style.animations).iteration_count =
                resolver.with_resolved_str(value, variables, |resolved| {
                    parse_animation_iteration_count(first_comma_item(resolved))
                })
        }
        "animation-direction" => {
            first_animation_mut(&mut style.animations).direction =
                resolver.with_resolved_str(value, variables, |resolved| {
                    parse_animation_direction(first_comma_item(resolved))
                })
        }
        "animation-fill-mode" => {
            first_animation_mut(&mut style.animations).fill_mode =
                resolver.with_resolved_str(value, variables, |resolved| {
                    parse_animation_fill_mode(first_comma_item(resolved))
                })
        }
        "animation-play-state" => {
            first_animation_mut(&mut style.animations).play_state =
                resolver.with_resolved_str(value, variables, |resolved| {
                    parse_animation_play_state(first_comma_item(resolved))
                })
        }
        "animation" => {
            style.animations =
                parse_animation_shorthand(&resolver.resolve_animation_shorthand(value, variables))
                    .into()
        }
        "transform-origin" => {
            style.transform_origin = resolver
                .with_resolved_str(value, variables, |resolved| parse_transform_origin(resolved))
        }
        "overflow" => {
            let (x, y) = resolver.with_resolved_str(value, variables, |resolved| {
                parse_overflow_shorthand(resolved)
            });
            style.overflow_x = x;
            style.overflow_y = y;
        }
        "overflow-x" => {
            style.overflow_x =
                resolver.with_resolved_str(value, variables, |resolved| parse_overflow(resolved))
        }
        "overflow-y" => {
            style.overflow_y =
                resolver.with_resolved_str(value, variables, |resolved| parse_overflow(resolved))
        }
        "scrollbar-gutter" => {
            if let Some(gutter) =
                resolver.with_resolved_str(value, variables, ScrollbarGutter::from_css)
            {
                style.scrollbar_gutter = gutter;
                style.scrollbar_gutter_explicit = true;
            }
        }
        "width" => style.set_box_size(
            FontLengthSlot::Width,
            resolver.with_resolved_str(value, variables, parse_box_size),
        ),
        "height" => style.set_box_size(
            FontLengthSlot::Height,
            resolver.with_resolved_str(value, variables, parse_box_size),
        ),
        "min-width" => style.set_box_size(
            FontLengthSlot::MinWidth,
            resolver.with_resolved_str(value, variables, parse_box_size_constraint),
        ),
        "max-width" => style.set_box_size(
            FontLengthSlot::MaxWidth,
            resolver.with_resolved_str(value, variables, parse_box_size_constraint),
        ),
        "min-height" => style.set_box_size(
            FontLengthSlot::MinHeight,
            resolver.with_resolved_str(value, variables, parse_box_size_constraint),
        ),
        "max-height" => style.set_box_size(
            FontLengthSlot::MaxHeight,
            resolver.with_resolved_str(value, variables, parse_box_size_constraint),
        ),
        "aspect-ratio" => {
            style.aspect_ratio =
                resolver.with_resolved_str(value, variables, |resolved| parse_aspect_ratio(resolved))
        }
        "flex-grow" => style.flex_grow = resolver.resolve_number_with_variables(value, variables),
        "flex-shrink" => {
            style.flex_shrink = resolver.resolve_number_with_variables(value, variables)
        }
        "flex-basis" => {
            style.flex_basis =
                resolver.with_resolved_str(value, variables, |resolved| parse_dimension(resolved))
        }
        "flex" => {
            resolver.with_resolved_str(value, variables, |resolved| {
                let v = resolved.trim();
                if v == "none" {
                    style.flex_grow = 0.0;
                    style.flex_shrink = 0.0;
                    style.flex_basis = Dimension::Auto;
                } else if v == "auto" {
                    style.flex_grow = 1.0;
                    style.flex_shrink = 1.0;
                    style.flex_basis = Dimension::Auto;
                } else if let Ok(n) = v.parse::<f32>() {
                    style.flex_grow = n;
                    style.flex_shrink = 1.0;
                    style.flex_basis = Dimension::Px(0.0);
                } else {
                    apply_flex_shorthand(style, v);
                }
            });
        }
        "flex-wrap" => {
            style.flex_wrap = resolver.with_resolved_str(value, variables, |resolved| match resolved {
                "wrap" => FlexWrap::Wrap,
                "wrap-reverse" => FlexWrap::WrapReverse,
                _ => FlexWrap::NoWrap,
            });
        }
        "align-self" => {
            style.align_self = resolver.with_resolved_str(value, variables, |resolved| match resolved {
                "auto" => AlignSelf::Auto,
                "start" | "flex-start" => AlignSelf::Start,
                "end" | "flex-end" => AlignSelf::End,
                "center" => AlignSelf::Center,
                "baseline" => AlignSelf::Baseline,
                _ => AlignSelf::Stretch,
            });
        }
        "align-content" => {
            style.align_content = resolver.with_resolved_str(value, variables, |resolved| match resolved {
                "start" | "flex-start" => AlignContent::Start,
                "end" | "flex-end" => AlignContent::End,
                "center" => AlignContent::Center,
                "space-between" => AlignContent::SpaceBetween,
                "space-around" => AlignContent::SpaceAround,
                "space-evenly" => AlignContent::SpaceEvenly,
                _ => AlignContent::Stretch,
            });
        }
        "flex-direction" => {
            style.direction = resolver.with_resolved_str(value, variables, |resolved| match resolved {
                "column" => FlexDirection::Column,
                "column-reverse" => FlexDirection::ColumnReverse,
                "row-reverse" => FlexDirection::RowReverse,
                _ => FlexDirection::Row,
            });
        }
        "direction" => {
            resolver.with_resolved_str(value, variables, |resolved| match resolved {
                "rtl" => style.text_direction = TextDirection::Rtl,
                "ltr" => style.text_direction = TextDirection::Ltr,
                other => tracing::warn!(
                    "direction: {other} is not valid; use flex-direction for layout direction"
                ),
            });
        }
        "justify-content" => {
            style.justify_content = resolver.with_resolved_str(value, variables, |resolved| match resolved {
                "center" => JustifyContent::Center,
                "end" | "flex-end" => JustifyContent::End,
                "space-between" => JustifyContent::SpaceBetween,
                "space-around" => JustifyContent::SpaceAround,
                "space-evenly" => JustifyContent::SpaceEvenly,
                _ => JustifyContent::Start,
            });
        }
        "align-items" => {
            style.align_items = resolver.with_resolved_str(value, variables, |resolved| match resolved {
                "center" => AlignItems::Center,
                "start" | "flex-start" => AlignItems::Start,
                "end" | "flex-end" => AlignItems::End,
                _ => AlignItems::Stretch,
            });
        }
        "text-align" => {
            style.text_align = resolver.with_resolved_str(value, variables, |resolved| match resolved {
                "center" => TextAlign::Center,
                "right" => TextAlign::Right,
                _ => TextAlign::Left,
            });
        }
        "display" => {
            style.display = resolver.with_resolved_str(value, variables, |resolved| match resolved {
                "none" => Display::None,
                _ => Display::Flex,
            });
        }
        "visibility" => {
            style.visibility = resolver.with_resolved_str(value, variables, |resolved| match resolved {
                "hidden" => Visibility::Hidden,
                "collapse" => Visibility::Collapse,
                _ => Visibility::Visible,
            });
        }
        "pointer-events" => {
            style.pointer_events =
                resolver.with_resolved_str(value, variables, |resolved| match resolved.trim() {
                    "auto" => Some(PointerEvents::Auto),
                    "none" => Some(PointerEvents::None),
                    _ => None,
                });
        }
        "cursor" => {
            style.cursor = resolver.with_resolved_str(value, variables, Cursor::from_css);
        }
        "position" => {
            style.position = resolver.with_resolved_str(value, variables, |resolved| match resolved {
                "relative" => Position::Relative,
                "absolute" => Position::Absolute,
                "fixed" => Position::Fixed,
                _ => Position::Static,
            });
        }
        "z-index" => {
            let v = resolver.resolve_value_with_variables(value, variables);
            style.z_index = v.trim().parse::<i32>().unwrap_or(0);
        }
        "mix-blend-mode" => {
            style.mix_blend_mode = resolver.with_resolved_str(value, variables, |resolved| match resolved.trim() {
                "multiply" => BlendMode::Multiply,
                "screen" => BlendMode::Screen,
                _ => BlendMode::Normal,
            });
        }
        "top" => {
            (style.inset_top, style.inset_percent.top) =
                resolver.with_resolved_str(value, variables, parse_inset)
        }
        "right" => {
            (style.inset_right, style.inset_percent.right) =
                resolver.with_resolved_str(value, variables, parse_inset)
        }
        "bottom" => {
            (style.inset_bottom, style.inset_percent.bottom) =
                resolver.with_resolved_str(value, variables, parse_inset)
        }
        "left" => {
            (style.inset_left, style.inset_percent.left) =
                resolver.with_resolved_str(value, variables, parse_inset)
        }
        "inset" => {
            let [top, right, bottom, left] =
                resolver.with_resolved_str(value, variables, parse_inset_shorthand);
            (style.inset_top, style.inset_percent.top) = top;
            (style.inset_right, style.inset_percent.right) = right;
            (style.inset_bottom, style.inset_percent.bottom) = bottom;
            (style.inset_left, style.inset_percent.left) = left;
        }
        "tooltip-anchor" => {
            let resolved = resolver.resolve_value_with_variables_mode(value, variables, false);
            if let Some(anchor) = TooltipAnchor::from_css(&resolved) {
                style.tooltip_anchor = anchor;
            }
        }
        "tooltip-offset" => {
            let resolved = resolver.resolve_value_with_variables_mode(value, variables, false);
            let parts: Vec<&str> = resolved.split_whitespace().collect();
            if parts.len() == 2 {
                if let (Ok(x), Ok(y)) = (
                    super::parse::trim_px_suffix(parts[0]).parse::<f32>(),
                    super::parse::trim_px_suffix(parts[1]).parse::<f32>(),
                ) {
                    style.tooltip_offset = Some((x, y));
                }
            }
        }
    }
}

pub(super) fn selector_to_diagnostic_string(selector: &Selector) -> String {
    match selector {
        Selector::Universal => "*".to_string(),
        Selector::Module(_) => String::new(),
        Selector::Tag(tag) => tag.clone(),
        Selector::Class(class) => format!(".{class}"),
        Selector::Id(id) => format!("#{id}"),
        Selector::State(tag, state) => format!("{tag}:{state}"),
        Selector::PseudoElement(host, part) => {
            format!("{}::{part}", selector_to_diagnostic_string(host))
        }
        Selector::Compound(parts) => parts
            .iter()
            .map(selector_to_diagnostic_string)
            .collect::<Vec<_>>()
            .join(""),
        Selector::Complex(ancestor, combinator, subject) => format!(
            "{}{}{}",
            selector_to_diagnostic_string(ancestor),
            match combinator {
                mesh_core_component::style::Combinator::Descendant => " ",
                mesh_core_component::style::Combinator::Child => " > ",
            },
            selector_to_diagnostic_string(subject)
        ),
    }
}

/// One pass of a node's cascade. Custom properties are applied for every
/// matching rule before any other declaration, so `var(--x)` sees the `--x`
/// a later rule declares on the same node, as CSS's computed-value order does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DeclarationPass {
    CustomProperties,
    Properties,
}

impl DeclarationPass {
    pub(super) fn includes(self, declaration: &IndexedDeclaration) -> bool {
        matches!(declaration.property, IndexedProperty::Custom(_))
            == (self == Self::CustomProperties)
    }
}

/// A theme selector rule that matches the node being resolved.
pub(super) struct MatchedThemeRule<'a> {
    scope: &'a str,
    index: usize,
    declarations: Arc<[IndexedDeclaration]>,
}
