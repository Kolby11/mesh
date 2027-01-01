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
        attrs.context = parent_style.map_or_else(crate::style::ambient_context, |style| style.context);
        attrs.ancestry = parent_style.map_or_else(Default::default, |style| style.child_ancestry);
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
        attrs.context = parent_style.map_or_else(crate::style::ambient_context, |style| style.context);
        attrs.ancestry = parent_style.map_or_else(Default::default, |style| style.child_ancestry);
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

    /// Resolve a live node in isolation, from the custom properties, context
    /// and ancestry its last restyle left on it.
    #[cfg(test)]
    pub(crate) fn resolve_node_style_with_diagnostics_for_node_indexed(
        &self,
        rules: &[StyleRule],
        index: &StyleRuleIndex,
        node: &mut crate::tree::WidgetNode,
        context: StyleContext,
    ) -> (ComputedStyle, Vec<StyleDiagnostic>) {
        debug_assert!(index.is_for(rules));
        let variables = node.computed_style.custom_properties.clone();
        let node_context = node.computed_style.context;
        let ancestry = node.computed_style.ancestry;
        let attrs = StyleNodeAttrs::from_node(node)
            .with_context(node_context)
            .with_ancestry(ancestry);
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
        let index = StyleRuleIndex::for_owned_rules(rules);
        self.resolve_node_style_with_attrs_indexed(rules, &index, attrs, context)
    }

    pub(super) fn resolve_node_style_with_attrs_no_diagnostics(
        &self,
        rules: &[StyleRule],
        attrs: &StyleNodeAttrs,
        context: StyleContext,
    ) -> ComputedStyle {
        let index = StyleRuleIndex::for_owned_rules(rules);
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

    /// The colour inheritance starts from: the theme's `node` rule over the
    /// core default.
    pub fn root_color(&self) -> Color {
        self.cached_theme_component_defaults_no_diagnostics("node", None)
            .style
            .color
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
        let mut variables = HashMap::default();
        let mut diagnostics = Vec::new();
        self.apply_theme_component_defaults(
            &mut style,
            tag,
            module_id,
            Some(&mut diagnostics),
            &mut variables,
        );
        let mut defaults = ThemeComponentDefaults::new(style, variables);
        defaults.animation_diagnostics = diagnostics
            .into_iter()
            .filter(|diagnostic| {
                super::is_animation_diagnostic(&diagnostic.property, &diagnostic.message)
            })
            .map(|diagnostic| diagnostic.message)
            .collect();
        let cached = Rc::new(defaults);
        remember_shared_theme_defaults(
            self.theme,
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
        let mut variables_scope =
            VariableScope::new(inherited_variables.cloned().unwrap_or_default());
        let mut style = if let Some(initial) = attrs.part_initial {
            // A part never takes its host tag's theme defaults (`slider { … }`
            // sizes the control, not its thumb).
            initial.clone()
        } else {
            let defaults = if let Some(diagnostics) = diagnostics.as_mut() {
                let (defaults, messages) =
                    self.cached_theme_component_defaults_with_diagnostics(
                        attrs.tag,
                        attrs.module_id(),
                    );
                diagnostics.extend(messages);
                defaults
            } else {
                self.cached_theme_component_defaults_no_diagnostics(attrs.tag, attrs.module_id())
            };
            for message in &defaults.animation_diagnostics {
                self.note_animation_message(message);
            }
            if !defaults.variables.is_empty() && variables_scope.variables().is_empty() {
                variables_scope = VariableScope::new(defaults.variables.clone());
            } else if !defaults.variables.is_empty()
                && !inherited_variables
                    .is_some_and(|inherited| defaults.known_satisfied_by(inherited))
            {
                for (name, value) in defaults.variables.iter() {
                    variables_scope.insert_variable(name, value);
                }
                if let Some(inherited) = inherited_variables
                    && variables_scope.is_unchanged()
                {
                    *defaults.satisfied_by.borrow_mut() = Some(inherited.clone());
                }
            }
            defaults.style.clone()
        };
        let module_id = attrs.module_id();
        if self.theme.has_context_layers_for_module(module_id) {
            for (name, value) in
                context_token_overrides(self.theme, attrs.context, attrs.module_scope, module_id)
                    .iter()
            {
                variables_scope.insert_variable(name, value);
            }
        }
        let mut explicit_properties = StylePropertyMask::default();
        let ancestry = index.effective_ancestry(attrs.ancestry);

        MATCHED_RULE_SCRATCH.with(|matched| {
            let mut matched = matched.borrow_mut();
            matched.clear();
            index.for_each_candidate_rule_index(attrs, |rule_idx| {
                let Some(rule) = rules.get(rule_idx) else {
                    return;
                };
                let started = attribution.is_some().then(std::time::Instant::now);
                if rule_matches_attrs(rule, attrs, context)
                    && index.ancestry_satisfies(rule_idx, &ancestry)
                {
                    matched.push(rule_idx);
                    if let (Some(attribution), Some(started)) =
                        (attribution.as_deref_mut(), started)
                    {
                        attribution.record(rule_idx, started.elapsed());
                    }
                }
            });
            let inline_declarations = attrs.inline_style.map(cached_inline_style);
            if let Some(CachedInlineStyle::Error(error)) = &inline_declarations {
                let message = error.to_string();
                self.note_animation_diagnostic("style", &message);
                if let Some(diagnostics) = diagnostics.as_mut() {
                    diagnostics.push(StyleDiagnostic {
                        property: "style".into(),
                        selector: Some("@inline".into()),
                        message,
                    });
                }
            }

            let theme_rules = self.matched_theme_rules(attrs);
            for pass in [
                DeclarationPass::CustomProperties,
                DeclarationPass::Properties,
            ] {
                self.apply_theme_style_rules(
                    &mut style,
                    &theme_rules,
                    &mut diagnostics,
                    &mut variables_scope,
                    pass,
                    &mut explicit_properties,
                );
                for &rule_idx in matched.iter() {
                    let rule = &rules[rule_idx];
                    let selector = diagnostics
                        .as_ref()
                        .map(|_| index.selector_diagnostic(rule_idx, rule));
                    for decl in index
                        .declarations(rule_idx, rule)
                        .iter()
                        .filter(|decl| pass.includes(decl))
                    {
                        let diagnostic_sink = selector.zip(diagnostics.as_deref_mut());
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
        if style.overflow_x.is_scrollable() || style.overflow_y.is_scrollable() {
            let variables = variables_scope.variables();
            if !style.scrollbar_gutter_explicit {
                let raw = match variables.get("--scrollbar-gutter") {
                    Some(value) => {
                        Some(self.resolve_value_with_variables_mode(value, variables, false))
                    }
                    None => match self.cached_theme_token_value("--scrollbar-gutter") {
                        CachedThemeTokenValue::String(value) => Some(value.to_string()),
                        _ => None,
                    },
                };
                if let Some(gutter) = raw.as_deref().and_then(ScrollbarGutter::from_css) {
                    style.scrollbar_gutter = gutter;
                }
            }
            let thickness = match variables.get("--scrollbar-thickness") {
                Some(value) => Some(super::super::parse::parse_px(
                    &self.resolve_value_with_variables_mode(value, variables, false),
                )),
                None => match self.cached_theme_token_value("--scrollbar-thickness") {
                    CachedThemeTokenValue::Number(value) => Some(value as f32),
                    CachedThemeTokenValue::String(value) => {
                        Some(super::super::parse::parse_px(value.as_ref()))
                    }
                    _ => None,
                },
            };
            style.fallback_scrollbar_thickness =
                thickness.filter(|value| value.is_finite() && *value >= 1.0);
        }
        style.custom_properties = variables_scope.finish();
        style.context = attrs.context;
        style.ancestry = ancestry;
        style.child_ancestry = index.child_ancestry(attrs, ancestry);
        // A node above its context's content budget leaves layout, paint,
        // hit testing and the semantic tree, as a `hidden` node does.
        if let Some(tier) = attrs.priority
            && attrs.pseudo_element.is_none()
            && !attrs.context.shows_priority(tier)
        {
            style.display = Display::None;
        }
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
        let mut default_variables = HashMap::default();
        self.apply_theme_component_defaults(
            &mut style,
            tag,
            module_id,
            Some(&mut diagnostics),
            &mut default_variables,
        );
        let cached = (
            Rc::new(ThemeComponentDefaults::new(style, default_variables)),
            diagnostics,
        );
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

#[cfg(test)]
mod module_context_token_tests {
    use super::*;
    use crate::Prop;
    use crate::tree::WidgetNode;
    use mesh_core_theme::ContextWrites;

    #[test]
    fn module_context_token_layers_apply_only_to_matching_module_subtree() {
        let pack = mesh_core_theme::parse_theme_css(
            "pack",
            "Pack",
            r#"
            @module "@x/y" {
                :root { --foo: 12px; }
                @context (density: compact) {
                    :root { --foo: 6px; }
                }
            }
            "#,
        )
        .unwrap();
        let mut theme = mesh_core_theme::Theme::compose_layers(
            &mesh_core_theme::default_theme(),
            &pack,
            "@me/pack:pack",
            "dark",
            Vec::new(),
            &Default::default(),
        )
        .unwrap();
        theme.set_root_context(&ContextWrites::default());
        assert!(theme.context_layers().is_empty());
        assert!(theme.has_context_layers_for_module(Some("@x/y")));
        assert!(!theme.has_context_layers_for_module(Some("@other/z")));

        let parsed = mesh_core_component::parse_component_shared(
            "<template><box /></template><style>.card { gap: var(--foo, 20px); }</style>",
        )
        .unwrap();
        let rules = &parsed.style.as_ref().expect("style block").rules;

        let make_card = |module: &str| {
            let mut node = WidgetNode::new("box");
            node.attributes.insert(Prop::Class, "card".into());
            node.set_module_id(module);
            node
        };

        let (compact_writes, diagnostics) =
            ContextWrites::from_json(&serde_json::json!({ "density": "compact" }));
        assert!(diagnostics.is_empty());

        let mut root = WidgetNode::new("surface");
        // Root-context node inside @x/y keeps the folded root value (12px).
        root.children.push(make_card("@x/y"));

        // Non-root compact subtree with siblings from @x/y and @other/z.
        let mut compact = WidgetNode::new("box");
        compact.set_context_writes(compact_writes.intern());
        compact.children.push(make_card("@x/y"));
        compact.children.push(make_card("@other/z"));
        root.children.push(compact);

        let context = StyleContext {
            container_width: 800.0,
            container_height: 600.0,
        };
        StyleResolver::new(&theme)
            .with_finalized_memo_styles(true)
            .restyle_subtree_children_cached(&mut root, rules, context, &mut None);

        assert_eq!(root.children[0].computed_style.gap, 12.0);
        assert_eq!(root.children[1].children[0].computed_style.gap, 6.0);
        assert_eq!(root.children[1].children[1].computed_style.gap, 20.0);
        assert!(!root.children[1].children[1]
            .computed_style
            .custom_properties
            .contains_key("--foo"));
    }
}
