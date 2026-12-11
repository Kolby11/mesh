use super::StyleResolver;
use super::attrs::*;
use super::cache::*;
use super::declaration::DeclarationPass;
use super::index::*;
use super::matching::*;
use crate::style::*;
use crate::tree::NodeState;
use mesh_core_component::style::StyleRule;
use std::collections::HashMap;
use std::rc::Rc;

fn initial_element_style(tag: &str) -> ComputedStyle {
    if crate::element_runtime_tag_for_tag(tag) == Some("scroll") {
        ComputedStyle {
            direction: FlexDirection::Column,
            overflow_x: Overflow::Hidden,
            overflow_y: Overflow::Auto,
            ..Default::default()
        }
    } else {
        ComputedStyle::default()
    }
}

impl<'a> StyleResolver<'a> {
    pub fn resolve_node_style(
        &self,
        rules: &[StyleRule],
        tag: &str,
        classes: &[String],
        id: Option<&str>,
        context: StyleContext,
        state: NodeState,
    ) -> ComputedStyle {
        let attrs = StyleNodeAttrs::new(tag, classes, id, state);
        self.resolve_node_style_with_attrs_no_diagnostics(rules, &attrs, context)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn resolve_node_style_for_module(
        &self,
        rules: &[StyleRule],
        tag: &str,
        classes: &[String],
        id: Option<&str>,
        context: StyleContext,
        state: NodeState,
        module_id: Option<&str>,
    ) -> ComputedStyle {
        let mut attrs = StyleNodeAttrs::new(tag, classes, id, state);
        attrs.module_id = module_id;
        self.resolve_node_style_with_attrs_no_diagnostics(rules, &attrs, context)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn resolve_node_style_for_module_indexed(
        &self,
        rules: &[StyleRule],
        index: &StyleRuleIndex,
        tag: &str,
        classes: &[String],
        id: Option<&str>,
        context: StyleContext,
        state: NodeState,
        module_id: Option<&str>,
    ) -> ComputedStyle {
        debug_assert!(index.is_for(rules));
        let mut attrs = StyleNodeAttrs::new(tag, classes, id, state);
        attrs.module_id = module_id;
        self.resolve_node_style_with_attrs_indexed_no_diagnostics(rules, index, &attrs, context)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn resolve_node_style_for_module_indexed_with_parent_style(
        &self,
        rules: &[StyleRule],
        index: &StyleRuleIndex,
        tag: &str,
        classes: &[String],
        id: Option<&str>,
        context: StyleContext,
        state: NodeState,
        module_id: Option<&str>,
        parent_style: Option<&ComputedStyle>,
    ) -> ComputedStyle {
        debug_assert!(index.is_for(rules));
        let mut attrs = StyleNodeAttrs::new(tag, classes, id, state);
        attrs.module_id = module_id;
        self.resolve_node_style_with_attrs_indexed_inner(
            rules,
            index,
            &attrs,
            context,
            None,
            None,
            parent_style.map(|style| &style.custom_properties),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn resolve_node_style_for_module_indexed_with_inline_style(
        &self,
        rules: &[StyleRule],
        index: &StyleRuleIndex,
        tag: &str,
        classes: &[String],
        id: Option<&str>,
        inline_style: Option<&str>,
        context: StyleContext,
        state: NodeState,
        module_id: Option<&str>,
    ) -> ComputedStyle {
        debug_assert!(index.is_for(rules));
        let mut attrs = StyleNodeAttrs::new(tag, classes, id, state);
        attrs.module_id = module_id;
        attrs.inline_style = inline_style;
        self.resolve_node_style_with_attrs_indexed_no_diagnostics(rules, index, &attrs, context)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn resolve_node_style_for_module_indexed_with_inline_style_and_parent_style(
        &self,
        rules: &[StyleRule],
        index: &StyleRuleIndex,
        tag: &str,
        classes: &[String],
        id: Option<&str>,
        inline_style: Option<&str>,
        parts: Option<&str>,
        context: StyleContext,
        state: NodeState,
        module_id: Option<&str>,
        parent_style: Option<&ComputedStyle>,
    ) -> ComputedStyle {
        debug_assert!(index.is_for(rules));
        let mut attrs = StyleNodeAttrs::new(tag, classes, id, state);
        attrs.module_id = module_id;
        attrs.inline_style = inline_style;
        attrs.parts = parts;
        self.resolve_node_style_with_attrs_indexed_inner(
            rules,
            index,
            &attrs,
            context,
            None,
            None,
            parent_style.map(|style| &style.custom_properties),
        )
    }

    pub fn resolve_node_style_with_diagnostics(
        &self,
        rules: &[StyleRule],
        tag: &str,
        classes: &[String],
        id: Option<&str>,
        context: StyleContext,
        state: NodeState,
    ) -> (ComputedStyle, Vec<StyleDiagnostic>) {
        self.resolve_node_style_with_diagnostics_for_module(
            rules, tag, classes, id, context, state, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn resolve_node_style_with_diagnostics_for_module(
        &self,
        rules: &[StyleRule],
        tag: &str,
        classes: &[String],
        id: Option<&str>,
        context: StyleContext,
        state: NodeState,
        module_id: Option<&str>,
    ) -> (ComputedStyle, Vec<StyleDiagnostic>) {
        let mut attrs = StyleNodeAttrs::new(tag, classes, id, state);
        attrs.module_id = module_id;
        self.resolve_node_style_with_attrs(rules, &attrs, context)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn resolve_node_style_with_diagnostics_for_module_indexed(
        &self,
        rules: &[StyleRule],
        index: &StyleRuleIndex,
        tag: &str,
        classes: &[String],
        id: Option<&str>,
        context: StyleContext,
        state: NodeState,
        module_id: Option<&str>,
    ) -> (ComputedStyle, Vec<StyleDiagnostic>) {
        debug_assert!(index.is_for(rules));
        let mut attrs = StyleNodeAttrs::new(tag, classes, id, state);
        attrs.module_id = module_id;
        self.resolve_node_style_with_attrs_indexed(rules, index, &attrs, context)
    }

    /// Resolve a live widget node through an existing rule index while reusing
    /// the node's cached class tokens.
    ///
    /// Runtime diagnostic passes run immediately after the ordinary restyle,
    /// which has already refreshed this cache. Taking the node directly avoids
    /// rebuilding an owned `Vec<String>` from its `class` attribute for every
    /// node in the tree. The finalized custom properties preserve inherited
    /// variables when the diagnostic pass resolves this node in isolation.
    pub fn resolve_node_style_with_diagnostics_for_node_indexed(
        &self,
        rules: &[StyleRule],
        index: &StyleRuleIndex,
        node: &mut crate::tree::WidgetNode,
        context: StyleContext,
    ) -> (ComputedStyle, Vec<StyleDiagnostic>) {
        debug_assert!(index.is_for(rules));
        let variables = node.computed_style.custom_properties.clone();
        let attrs = StyleNodeAttrs::from_node(node);
        let mut diagnostics = Vec::new();
        let style = self.resolve_node_style_with_attrs_indexed_inner(
            rules,
            index,
            &attrs,
            context,
            Some(&mut diagnostics),
            None,
            Some(&variables),
        );
        (style, diagnostics)
    }

    pub(super) fn resolve_node_style_with_attrs(
        &self,
        rules: &[StyleRule],
        attrs: &StyleNodeAttrs,
        context: StyleContext,
    ) -> (ComputedStyle, Vec<StyleDiagnostic>) {
        let index = StyleRuleIndex::new(rules);
        self.resolve_node_style_with_attrs_indexed(rules, &index, attrs, context)
    }

    pub(super) fn resolve_node_style_with_attrs_no_diagnostics(
        &self,
        rules: &[StyleRule],
        attrs: &StyleNodeAttrs,
        context: StyleContext,
    ) -> ComputedStyle {
        let index = StyleRuleIndex::new(rules);
        self.resolve_node_style_with_attrs_indexed_no_diagnostics(rules, &index, attrs, context)
    }

    pub(super) fn resolve_node_style_with_attrs_indexed_no_diagnostics(
        &self,
        rules: &[StyleRule],
        index: &StyleRuleIndex,
        attrs: &StyleNodeAttrs,
        context: StyleContext,
    ) -> ComputedStyle {
        self.resolve_node_style_with_attrs_indexed_inner(
            rules, index, attrs, context, None, None, None,
        )
    }

    pub(super) fn cached_theme_component_defaults_no_diagnostics(
        &self,
        tag: &str,
        module_id: Option<&str>,
    ) -> Rc<ThemeComponentDefaults> {
        if let Some(recent) = self.recent_theme_defaults(tag, module_id) {
            return recent;
        }

        if let Some(cached) = shared_theme_defaults(
            self.theme.revision(),
            self.props_fingerprint,
            &self.props,
            tag,
            module_id,
        ) {
            self.remember_theme_defaults(tag, module_id, &cached);
            return cached;
        }

        let mut style = initial_element_style(tag);
        let mut variables = HashMap::new();
        self.apply_theme_component_defaults(&mut style, tag, module_id, None, &mut variables);
        let cached = Rc::new(ThemeComponentDefaults::new(style, variables));
        remember_shared_theme_defaults(
            self.theme.revision(),
            self.props_fingerprint,
            &self.props,
            tag,
            module_id,
            &cached,
        );
        self.remember_theme_defaults(tag, module_id, &cached);
        cached
    }

    /// Look for `(module_id, tag)` in the comparison-keyed front cache.
    ///
    /// Most-recently-used order, so the run of sibling nodes sharing a tag
    /// answers on the first compare.
    pub(super) fn recent_theme_defaults(
        &self,
        tag: &str,
        module_id: Option<&str>,
    ) -> Option<Rc<ThemeComponentDefaults>> {
        let mut recent = self.theme_default_recent.borrow_mut();
        let position = recent
            .iter()
            .position(|entry| entry.tag == tag && entry.module_id.as_deref() == module_id)?;
        if position > 0 {
            recent[..=position].rotate_right(1);
        }
        Some(Rc::clone(&recent[0].defaults))
    }

    pub(super) fn remember_theme_defaults(
        &self,
        tag: &str,
        module_id: Option<&str>,
        defaults: &Rc<ThemeComponentDefaults>,
    ) {
        let mut recent = self.theme_default_recent.borrow_mut();
        if recent.len() == THEME_DEFAULT_RECENT_CAPACITY {
            recent.pop();
        }
        recent.insert(
            0,
            RecentThemeDefaults {
                module_id: module_id.map(str::to_owned),
                tag: tag.to_owned(),
                defaults: Rc::clone(defaults),
            },
        );
    }

    pub(super) fn resolve_node_style_with_attrs_indexed(
        &self,
        rules: &[StyleRule],
        index: &StyleRuleIndex,
        attrs: &StyleNodeAttrs,
        context: StyleContext,
    ) -> (ComputedStyle, Vec<StyleDiagnostic>) {
        let mut diagnostics = Vec::new();
        let style = self.resolve_node_style_with_attrs_indexed_inner(
            rules,
            index,
            attrs,
            context,
            Some(&mut diagnostics),
            None,
            None,
        );
        (style, diagnostics)
    }

    pub(super) fn resolve_node_style_with_attrs_indexed_inner(
        &self,
        rules: &[StyleRule],
        index: &StyleRuleIndex,
        attrs: &StyleNodeAttrs,
        context: StyleContext,
        mut diagnostics: Option<&mut Vec<StyleDiagnostic>>,
        mut attribution: Option<&mut StyleRuleAttribution>,
        inherited_variables: Option<&CustomProperties>,
    ) -> ComputedStyle {
        crate::frame_work::visit(crate::frame_work::Pass::StyleResolve);
        let context = StyleContext {
            container_width: context.container_width / self.theme.ui_scale(),
            container_height: context.container_height / self.theme.ui_scale(),
        };
        // `shared` holds the defaults by reference when they came from the
        // no-diagnostics cache; the diagnostics path still builds its own copy
        // because it also carries per-resolution diagnostics.
        let mut shared = None;
        let (mut style, default_variables) = if let Some(initial) = attrs.part_initial {
            // A part never takes its host tag's theme defaults (`slider { … }`
            // sizes the control, not its thumb).
            (initial.clone(), None)
        } else if let Some(diagnostics) = diagnostics.as_mut() {
            let (style, variables, default_diagnostics) =
                self.cached_theme_component_defaults_with_diagnostics(attrs.tag, attrs.module_id());
            diagnostics.extend(default_diagnostics);
            (style, Some(variables))
        } else {
            let defaults =
                self.cached_theme_component_defaults_no_diagnostics(attrs.tag, attrs.module_id());
            let style = defaults.style.clone();
            shared = Some(defaults);
            (style, None)
        };
        let mut explicit_properties = StylePropertyMask::default();

        let mut variables_scope =
            VariableScope::new(inherited_variables.cloned().unwrap_or_default());
        // Themes usually declare no default custom properties at all, so
        // the common case seeds nothing and the node keeps its parent's map.
        match (&shared, default_variables) {
            (Some(defaults), _)
                if !defaults.variables.is_empty()
                    && !inherited_variables
                        .is_some_and(|inherited| defaults.known_satisfied_by(inherited)) =>
            {
                for (name, value) in &defaults.variables {
                    variables_scope.insert_variable(name, value);
                }
                if let Some(inherited) = inherited_variables
                    && variables_scope.is_unchanged()
                {
                    *defaults.satisfied_by.borrow_mut() = Some(inherited.clone());
                }
            }
            (_, Some(variables)) => {
                for (name, value) in &variables {
                    variables_scope.insert_variable(name, value);
                }
            }
            _ => {}
        }

        MATCHED_RULE_SCRATCH.with(|matched| {
            let mut matched = matched.borrow_mut();
            matched.clear();
            index.for_each_candidate_rule_index(attrs, |rule_idx| {
                let Some(rule) = rules.get(rule_idx) else {
                    return;
                };
                let started = attribution.is_some().then(std::time::Instant::now);
                if rule_matches_attrs(rule, attrs, context) {
                    matched.push(rule_idx);
                    if let (Some(attribution), Some(started)) =
                        (attribution.as_deref_mut(), started)
                    {
                        attribution.record(rule_idx, started.elapsed());
                    }
                }
            });
            let inline_declarations = attrs.inline_style.map(cached_inline_style);
            if let Some(CachedInlineStyle::Error(error)) = &inline_declarations
                && let Some(diagnostics) = diagnostics.as_mut()
            {
                diagnostics.push(StyleDiagnostic {
                    property: "style".into(),
                    selector: Some("@inline".into()),
                    message: error.to_string(),
                });
            }

            for pass in [
                DeclarationPass::CustomProperties,
                DeclarationPass::Properties,
            ] {
                self.apply_theme_style_rules(
                    &mut style,
                    attrs,
                    &mut diagnostics,
                    &mut variables_scope,
                    pass,
                );
                for &rule_idx in matched.iter() {
                    let selector = index.selector_diagnostic(rule_idx);
                    for decl in index
                        .no_diagnostics_declarations(rule_idx)
                        .iter()
                        .filter(|decl| pass.includes(decl))
                    {
                        let diagnostic_sink = diagnostics
                            .as_mut()
                            .map(|diagnostics| (selector, &mut **diagnostics));
                        self.apply_indexed_declaration_with_mask(
                            &mut style,
                            decl,
                            diagnostic_sink,
                            &mut variables_scope,
                            Some(&mut explicit_properties),
                        );
                    }
                }
                if let Some(CachedInlineStyle::Declarations(declarations)) = &inline_declarations {
                    for declaration in declarations.iter().filter(|decl| pass.includes(decl)) {
                        let diagnostic_sink = diagnostics
                            .as_mut()
                            .map(|diagnostics| ("@inline", &mut **diagnostics));
                        self.apply_indexed_declaration_with_mask(
                            &mut style,
                            declaration,
                            diagnostic_sink,
                            &mut variables_scope,
                            Some(&mut explicit_properties),
                        );
                    }
                }
                for (rule, declarations) in self
                    .theme
                    .user_stylesheet()
                    .iter()
                    .zip(&self.user_declarations)
                {
                    if !self.user_rule_matches(rule, attrs) {
                        continue;
                    }
                    for declaration in declarations.iter().filter(|decl| pass.includes(decl)) {
                        let diagnostic_sink = diagnostics
                            .as_mut()
                            .map(|diagnostics| ("@user::part", &mut **diagnostics));
                        self.apply_indexed_declaration_with_mask(
                            &mut style,
                            declaration,
                            diagnostic_sink,
                            &mut variables_scope,
                            Some(&mut explicit_properties),
                        );
                    }
                }
            }
        });

        if attrs.tag == "icon" {
            let variables = variables_scope.variables();
            for (name, axis) in [
                ("--icon-fill", &mut style.icon_fill),
                ("--icon-weight", &mut style.icon_weight),
                ("--icon-grade", &mut style.icon_grade),
                ("--icon-optical-size", &mut style.icon_optical_size),
            ] {
                let value = match variables.get(name) {
                    Some(value) => self
                        .resolve_value_with_variables_mode(value, variables, false)
                        .trim()
                        .parse::<f32>()
                        .ok(),
                    None => match self.cached_theme_token_value(name) {
                        CachedThemeTokenValue::Number(value) => Some(value as f32),
                        CachedThemeTokenValue::String(value) => value.as_ref().trim().parse().ok(),
                        _ => None,
                    },
                };
                *axis = value.filter(|value| value.is_finite());
            }
        }
        style.custom_properties = variables_scope.finish();
        style.explicit_properties = explicit_properties;
        style.inherited_properties = StylePropertyMask::default();
        style.rescale_lengths(self.theme.ui_scale());
        style.rescale_text(self.theme.text_scale());
        style
    }

    pub(super) fn cached_theme_component_defaults_with_diagnostics(
        &self,
        tag: &str,
        module_id: Option<&str>,
    ) -> ThemeDefaultDiagnosticPrototype {
        let cached = if let Some(module_id) = module_id {
            self.module_theme_default_diagnostic_cache
                .borrow()
                .get(module_id)
                .and_then(|tags| tags.get(tag))
                .cloned()
        } else {
            self.theme_default_diagnostic_cache
                .borrow()
                .get(tag)
                .cloned()
        };
        if let Some(cached) = cached {
            return cached;
        }

        let mut style = initial_element_style(tag);
        let mut diagnostics = Vec::new();
        let mut default_variables = HashMap::new();
        self.apply_theme_component_defaults(
            &mut style,
            tag,
            module_id,
            Some(&mut diagnostics),
            &mut default_variables,
        );
        let cached = (style, default_variables, diagnostics);
        if let Some(module_id) = module_id {
            self.module_theme_default_diagnostic_cache
                .borrow_mut()
                .entry(module_id.to_owned())
                .or_default()
                .insert(tag.to_owned(), cached.clone());
        } else {
            self.theme_default_diagnostic_cache
                .borrow_mut()
                .insert(tag.to_owned(), cached.clone());
        }
        cached
    }
}
