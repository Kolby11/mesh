//! Template expression evaluation for previews built outside a live surface.

use mesh_core_capability::CapabilitySet;
use mesh_core_elements::VariableStore;
use mesh_core_frontend::{
    CompiledFrontendModule, FrontendCompositionResolver, TemplateExpressionResult,
};
use mesh_core_scripting::{ScriptContext, ScriptError};

/// Evaluates a component's template expressions with real Luau against a
/// fixed state snapshot, for
/// [`CompiledFrontendModule::build_preview_tree_with_state`].
///
/// The component's script does not run and the context has no capabilities,
/// so the preview shows exactly the supplied state and cannot reach services.
/// Imported components and slot contributions are not rendered.
pub struct PreviewExpressionEvaluator {
    context: ScriptContext,
}

impl PreviewExpressionEvaluator {
    /// Prepare `compiled`'s template expressions and publish every non-null
    /// member of `state` to them.
    pub fn new(
        compiled: &CompiledFrontendModule,
        state: &dyn VariableStore,
    ) -> Result<Self, ScriptError> {
        let mut context =
            ScriptContext::new(compiled.manifest.package.id.clone(), CapabilitySet::default())?;
        let expressions = mesh_core_frontend::collect_template_expressions(&compiled.component);
        context.compile_and_execute_component_with_compiled("", &[], &expressions)?;
        for name in state.keys() {
            if let Some(value) = state.get(&name).filter(|value| !value.is_null()) {
                context.seed_context_global(&name, value)?;
            }
        }
        Ok(Self { context })
    }
}

impl FrontendCompositionResolver for PreviewExpressionEvaluator {
    fn evaluate_template_expression(
        &self,
        _instance_key: &str,
        expression: &mesh_core_expression::CompiledExpression,
        locals: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<TemplateExpressionResult> {
        let (value, service_reads) = self
            .context
            .evaluate_compiled_template_expression(expression, locals)
            .ok()?;
        Some(TemplateExpressionResult {
            value,
            service_reads,
            failed: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Store(serde_json::Map<String, serde_json::Value>);

    impl VariableStore for Store {
        fn get(&self, name: &str) -> Option<serde_json::Value> {
            self.0.get(name).cloned()
        }

        fn keys(&self) -> Vec<String> {
            self.0.keys().cloned().collect()
        }
    }

    fn texts(node: &mesh_core_elements::WidgetNode, out: &mut Vec<String>) {
        if let Some(content) = node.attributes.get(mesh_core_elements::Prop::Content) {
            out.push(content.clone());
        }
        for child in &node.children {
            texts(child, out);
        }
    }

    #[test]
    fn previews_evaluate_text_attributes_conditionals_loops_and_directives() {
        let component = mesh_core_component::parse_component(
            r#"<template>
  <column>
    <text>{name}</text>
    <text content="{string.upper(name)}" />
    {#if admin}<text>admin</text>{:else}<text>guest</text>{/if}
    {#for item in items}<text>{item.label}</text>{/for}
    <box class="row" class:on={admin} style:opacity={fade} />
  </column>
</template>"#,
        )
        .unwrap();
        let compiled = CompiledFrontendModule {
            manifest: crate::component::testing::minimal_test_manifest("@test/preview"),
            source_path: "src/main.mesh".into(),
            component: component.into(),
            public_props: Default::default(),
            local_components: Default::default(),
            module_component_imports: Default::default(),
            watched_paths: Vec::new(),
            source_bytes: Default::default(),
        };
        let state = Store(
            serde_json::json!({
                "name": "Alice",
                "admin": true,
                "fade": 0.5,
                "items": [{"label": "one"}, {"label": "two"}],
            })
            .as_object()
            .unwrap()
            .clone(),
        );
        let evaluator = PreviewExpressionEvaluator::new(&compiled, &state).unwrap();
        let tree = compiled.build_preview_tree_with_state(
            &mesh_core_theme::default_theme(),
            400,
            300,
            &state,
            &evaluator,
        );
        let mut rendered = Vec::new();
        texts(&tree, &mut rendered);
        for expected in ["Alice", "ALICE", "admin", "one", "two"] {
            assert!(rendered.iter().any(|text| text == expected), "{expected}: {rendered:?}");
        }
        assert!(!rendered.iter().any(|text| text == "guest"));
        fn find_row(node: &mesh_core_elements::WidgetNode) -> Option<&mesh_core_elements::WidgetNode> {
            if node
                .attributes
                .get(mesh_core_elements::Prop::Class)
                .is_some_and(|classes| classes.split_whitespace().any(|class| class == "row"))
            {
                return Some(node);
            }
            node.children.iter().find_map(find_row)
        }
        let row = find_row(&tree).expect("row");
        assert!(
            row.attributes
                .get(mesh_core_elements::Prop::Class)
                .is_some_and(|classes| classes.split_whitespace().any(|class| class == "on"))
        );
        assert!((row.computed_style.opacity - 0.5).abs() < f32::EPSILON);
    }
}
