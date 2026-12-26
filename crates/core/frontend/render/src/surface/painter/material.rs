use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;

use mesh_core_elements::{NodeId, style::Color};
use skia_safe::{
    ImageFilter, Matrix, Picture, Rect, RuntimeEffect, SamplingOptions, image_filters,
    runtime_effect::RuntimeShaderBuilder,
};

use crate::display_list::DisplayMaterial;

use super::ClipRect;

const MAX_SOURCE_BYTES: usize = 2048;
/// One 8K output. A layer covers only the box's visible part, so every box
/// on a supported output fits.
const MAX_LAYER_PIXELS: f32 = 7680.0 * 4320.0;
const MATERIAL_CACHE_ENTRIES: usize = 32;

#[derive(Debug, Clone)]
pub(crate) struct NamedRenderPicture {
    pub(crate) picture: Picture,
    pub(crate) bounds: Rect,
}

impl PartialEq for NamedRenderPicture {
    fn eq(&self, other: &Self) -> bool {
        self.picture.unique_id() == other.picture.unique_id() && self.bounds == other.bounds
    }
}

type CompiledMaterial = Result<RuntimeEffect, String>;

thread_local! {
    static MATERIALS: RefCell<VecDeque<(Arc<str>, CompiledMaterial)>> =
        const { RefCell::new(VecDeque::new()) };
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PainterMaterial {
    pub(crate) shader: DisplayMaterial,
    pub(crate) node_id: NodeId,
    pub(crate) bounds: ClipRect,
    pub(crate) tint: Color,
    pub(crate) named_source: Option<NamedRenderPicture>,
}

impl PainterMaterial {
    pub(crate) fn image_filter(
        &self,
        crop: &Rect,
        input: Option<ImageFilter>,
        within_depth: bool,
    ) -> Result<ImageFilter, String> {
        if !within_depth {
            return Err("Material nesting exceeds the offscreen layer limit".into());
        }
        let width = i64::from(self.bounds.width);
        let height = i64::from(self.bounds.height);
        if width <= 0
            || height <= 0
            || crop.width() * crop.height() > MAX_LAYER_PIXELS
        {
            return Err("Material box exceeds the offscreen pixel limit".into());
        }
        let effect = compiled_material(&self.shader.source)?;
        let mut builder = RuntimeShaderBuilder::new(effect);
        let tint = [self.tint.r, self.tint.g, self.tint.b, self.tint.a]
            .map(|value| f32::from(value) / 255.0);
        for (name, data) in [
            ("time", &[self.shader.time][..]),
            ("values", &self.shader.values),
            ("tint", &tint),
            (
                "bounds",
                &[
                    self.bounds.x as f32,
                    self.bounds.y as f32,
                    width as f32,
                    height as f32,
                ],
            ),
        ] {
            builder
                .set_uniform_float(name, data)
                .map_err(|error| error.to_string())?;
        }
        let destination = Rect::from_xywh(
            self.bounds.x as f32, self.bounds.y as f32, width as f32, height as f32,
        );
        let frame = self.shader.input_source.as_ref().filter(|key| {
            mesh_core_resources::frame::is_frame_handle(&key.name)
        });
        let input = match (&self.named_source, frame) {
            (_, Some(key)) => {
                let image = crate::surface::icon::live_frame_image(&key.name)
                    .ok_or_else(|| "Material frame is unavailable for this target".to_string())?;
                Some(image_filters::image(
                    image,
                    None,
                    &destination,
                    SamplingOptions::from(skia_safe::FilterMode::Linear),
                ).ok_or_else(|| "Unable to sample the material frame".to_string())?)
            }
            (Some(source), _) => {
                let transform = Matrix::rect_2_rect(source.bounds, destination, None)
                    .ok_or_else(|| "Unable to place the material source in its layer".to_string())?;
                let picture = image_filters::picture(source.picture.clone(), &source.bounds)
                    .ok_or_else(|| "Unable to read the material source picture".to_string())?;
                Some(image_filters::matrix_transform(&transform, SamplingOptions::default(), picture)
                    .ok_or_else(|| "Unable to transform the material source picture".to_string())?)
            }
            (None, _) if self.shader.input_source.is_some() => {
                return Err("Material source is missing, ambiguous, or outside its limits".into());
            }
            (None, _) => input,
        };
        let input = image_filters::crop(crop, None, input);
        let filtered = image_filters::runtime_shader(&builder, "source", input)
            .ok_or_else(|| "Unable to create the material's subtree filter".to_string())?;
        image_filters::crop(crop, None, filtered)
            .ok_or_else(|| "Unable to clip the material to its layer".into())
    }
}

fn compiled_material(source: &Arc<str>) -> CompiledMaterial {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(format!(
            "Material programs are limited to {MAX_SOURCE_BYTES} bytes"
        ));
    }
    MATERIALS.with_borrow_mut(|cache| {
        if let Some(index) = cache.iter().position(|(cached, _)| cached == source) {
            let entry = cache.remove(index).expect("cached material index");
            let effect = entry.1.clone();
            cache.push_back(entry);
            return effect;
        }
        let effect = compile(source);
        if cache.len() >= MATERIAL_CACHE_ENTRIES {
            cache.pop_front();
        }
        cache.push_back((Arc::clone(source), effect.clone()));
        effect
    })
}

fn compile(source: &str) -> CompiledMaterial {
    if source.bytes().any(|byte| {
        !(byte.is_ascii_graphic() || byte.is_ascii_whitespace())
            || matches!(byte, b'{' | b'}' | b'[' | b']' | b'#' | b'\\')
    }) || source.bytes().filter(|&byte| byte == b'(').count() > 64
        || source.bytes().filter(|&byte| byte == b';').count() > 32
        || source
            .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
            .any(|word| matches!(word, "for" | "while" | "do" | "switch" | "main" | "discard"))
    {
        return Err("Material must be a bounded, loop-free SkSL fragment body".into());
    }
    let program = format!(
        "uniform shader source;\n\
         uniform float time;\n\
         uniform float4 values;\n\
         uniform float4 tint;\n\
         uniform float4 bounds;\n\
         half4 main(float2 p) {{\n{source}\n}}",
    );
    RuntimeEffect::make_for_shader(&program, None).map_err(|error| {
        let message = error
            .lines()
            .find(|line| line.starts_with("error:"))
            .unwrap_or(&error);
        format!(
            "Material compilation failed: {}",
            message.chars().take(200).collect::<String>()
        )
    })
}

#[cfg(test)]
mod tests {
    use crate::{FrontendRenderEngine, PixelBuffer};
    use mesh_core_elements::{LayoutRect, Prop, WidgetNode, style::Color};

    fn material_tree(program: &str) -> WidgetNode {
        let mut root = WidgetNode::new("box");
        root.id = 1;
        root.layout = LayoutRect {
            x: 3.0,
            y: 2.0,
            width: 20.0,
            height: 12.0,
        };
        root.attributes.insert(Prop::Material, program.into());
        root.attributes.insert(Prop::MaterialTime, "0.5".into());
        root.attributes
            .insert(Prop::MaterialValues, "0.2 0 0 0".into());
        root.computed_style.color = Color::from_hex("#00ff00").unwrap();
        let mut child = WidgetNode::new("box");
        child.id = 2;
        child.layout = LayoutRect {
            x: 7.0,
            y: 4.0,
            width: 12.0,
            height: 8.0,
        };
        child.computed_style.background_color = Color::from_hex("#ff0000").unwrap();
        root.children.push(child);
        root
    }

    fn pixel(buffer: &PixelBuffer, x: usize, y: usize) -> [u8; 4] {
        let offset = (y * buffer.width() as usize + x) * 4;
        buffer.data()[offset..offset + 4].try_into().unwrap()
    }

    #[test]
    fn material_frame_checks_the_audience_on_each_draw_and_follows_retirement() {
        use crate::ResourcePaintConsumer;
        use mesh_core_resources::frame::FrameOwner;

        let viewer = ResourcePaintConsumer::default();
        let other = ResourcePaintConsumer::default();
        let owner = FrameOwner::for_consumer(viewer.frame_audience());
        let handle = owner.publish("window", 1, 1, vec![0, 0, 255, 255]).unwrap();
        let engine = FrontendRenderEngine::new();
        let mut root = material_tree("return source.eval(p);");
        root.set_render_source_scope("fixture".into());
        root.attributes.insert(Prop::MaterialSource, handle.to_string());
        let draw = |consumer: &ResourcePaintConsumer| {
            let _paint = consumer.enter();
            let mut buffer = PixelBuffer::new(32, 24);
            engine.render_tree(&root, &mut buffer, 1.0);
            pixel(&buffer, 10, 8)
        };
        assert_eq!(draw(&viewer), [255, 0, 0, 255]);
        assert_eq!(draw(&other), [0, 0, 255, 255]);
        owner.publish("window", 1, 1, vec![0, 255, 0, 255]).unwrap();
        assert!(viewer.take_ready());
        assert!(!other.take_ready());
        assert_eq!(draw(&viewer), [0, 255, 0, 255]);
        assert!(owner.close("window"));
        assert!(viewer.take_ready());
        assert_eq!(draw(&viewer), [0, 0, 255, 255]);
    }

    #[test]
    fn child_material_requires_an_exported_parent_target_in_its_own_scope() {
        use crate::ResourcePaintConsumer;

        let parent = ResourcePaintConsumer::default();
        let child = ResourcePaintConsumer::default();
        let other = ResourcePaintConsumer::default();
        let engine = FrontendRenderEngine::new();
        let mut scene = WidgetNode::new("box");
        scene.id = 1;
        scene.layout.width = 32.0;
        scene.layout.height = 24.0;
        let mut target = WidgetNode::new("box");
        target.id = 2;
        target.set_render_source_scope("fixture".into());
        target.attributes.insert(Prop::RenderSource, "shared:preview".into());
        target.attributes.insert(Prop::RenderTarget, "16 12".into());
        target.computed_style.background_color = Color::from_hex("#0000ff").unwrap();
        scene.children.push(target);

        let publish = |scene: &WidgetNode| {
            let _paint = parent.enter();
            engine.render_tree(scene, &mut PixelBuffer::new(32, 24), 1.0);
        };
        let draw = |owner: &ResourcePaintConsumer, scope: &str| {
            let _paint = child.enter_child_of(owner);
            let mut consumer = material_tree("return source.eval(p);");
            consumer.set_render_source_scope(scope.into());
            consumer.attributes.insert(Prop::MaterialSource, "shared:preview".into());
            let mut buffer = PixelBuffer::new(32, 24);
            engine.render_tree(&consumer, &mut buffer, 1.0);
            pixel(&buffer, 10, 8)
        };
        let fallback = [0, 0, 255, 255];
        publish(&scene);
        assert_eq!(draw(&parent, "fixture"), fallback);
        scene.children[0].attributes.insert(Prop::RenderExport, "true".into());
        publish(&scene);
        assert!(child.take_ready());
        assert_eq!(draw(&parent, "fixture"), [255, 0, 0, 255]);
        assert_eq!(draw(&other, "fixture"), fallback);
        assert_eq!(draw(&parent, "other-instance"), fallback);

        scene.children[0].computed_style.background_color = Color::from_hex("#00ff00").unwrap();
        publish(&scene);
        assert!(child.take_ready());
        assert_eq!(draw(&parent, "fixture"), [0, 255, 0, 255]);
        let owner = mesh_core_resources::frame::FrameOwner::for_consumer(parent.frame_audience());
        let handle = owner.publish("test", 1, 1, vec![0, 0, 255, 255]).unwrap();
        let mut private = WidgetNode::new("image");
        private.id = 3;
        private.attributes.insert(Prop::Src, handle.to_string());
        private.computed_style.width = mesh_core_elements::style::Dimension::Px(16.0);
        private.computed_style.height = mesh_core_elements::style::Dimension::Px(12.0);
        scene.children[0].children.push(private);
        publish(&scene);
        assert!(child.take_ready());
        assert_eq!(draw(&parent, "fixture"), fallback, "capture cannot be re-exported");

        scene.children[0].children.clear();
        publish(&scene);
        assert!(child.take_ready());
        assert_eq!(draw(&parent, "fixture"), [0, 255, 0, 255]);

        scene.children.clear();
        publish(&scene);
        assert!(child.take_ready());
        assert_eq!(draw(&parent, "fixture"), fallback);
    }

    #[test]
    fn material_samples_only_its_subtree_and_accepts_bound_uniforms() {
        let root = material_tree(
            "half4 c = source.eval(p);\n\
             return half4(c.r * half(values.x), c.a * half(tint.g * time), 0, c.a);",
        );
        let engine = FrontendRenderEngine::new();
        let mut buffer = PixelBuffer::new(32, 24);
        engine.render_tree(&root, &mut buffer, 1.0);
        assert!(
            engine.painter_diagnostics().is_empty(),
            "{:?}",
            engine.painter_diagnostics()
        );
        let tinted = pixel(&buffer, 10, 8);
        assert_eq!(tinted[0], 0);
        assert!((126..=129).contains(&tinted[1]), "{tinted:?}");
        assert!((50..=52).contains(&tinted[2]), "{tinted:?}");
        assert_eq!(tinted[3], 255);
        assert_eq!(pixel(&buffer, 30, 8), [0; 4]);
    }

    #[test]
    fn full_screen_and_partly_offscreen_boxes_keep_their_material() {
        let engine = FrontendRenderEngine::new();
        for (output, layout) in [
            ((2880, 1800), (0.0, 0.0, 2880.0, 1800.0)),
            ((64, 48), (-3000.0, -3000.0, 9000.0, 9000.0)),
        ] {
            let mut root = material_tree("return half4(0, 1, 0, 1);");
            root.children.clear();
            root.layout = LayoutRect {
                x: layout.0,
                y: layout.1,
                width: layout.2,
                height: layout.3,
            };
            let mut buffer = PixelBuffer::new(output.0, output.1);
            engine.render_tree(&root, &mut buffer, 1.0);
            assert!(engine.painter_diagnostics().is_empty(), "{output:?}");
            let corner = (output.0 as usize - 1, output.1 as usize - 1);
            assert_eq!(pixel(&buffer, 0, 0), [0, 255, 0, 255], "{output:?}");
            assert_eq!(pixel(&buffer, corner.0, corner.1), [0, 255, 0, 255], "{output:?}");
        }
    }

    #[test]
    fn rejected_material_keeps_ordinary_pixels_and_names_the_source_node() {
        let root = material_tree("while (true) {} return half4(0);");
        let engine = FrontendRenderEngine::new();
        let mut buffer = PixelBuffer::new(32, 24);
        engine.render_tree(&root, &mut buffer, 1.0);
        assert_eq!(pixel(&buffer, 10, 8), [0, 0, 255, 255]);
        assert!(engine.painter_diagnostics().iter().any(|diagnostic| {
            diagnostic.source.as_ref().is_some_and(|source| {
                source.node_id == Some(1) && source.property.as_deref() == Some("material")
            })
        }));
    }

    #[test]
    fn nested_materials_read_the_result_of_the_inner_pass() {
        let mut root = material_tree("half4 c = source.eval(p); return half4(0, c.b, 0, c.a);");
        root.children[0].attributes.insert(
            Prop::Material,
            "half4 c = source.eval(p); return half4(0, 0, c.r, c.a);".into(),
        );
        let engine = FrontendRenderEngine::new();
        let mut buffer = PixelBuffer::new(32, 24);
        engine.render_tree(&root, &mut buffer, 1.0);
        assert_eq!(pixel(&buffer, 10, 8), [0, 255, 0, 255]);
        assert!(engine.painter_diagnostics().is_empty());
    }

    #[test]
    fn a_procedural_material_can_fill_a_transparent_box() {
        let mut root = material_tree("return half4(0, 1, 0, 1);");
        root.children.clear();
        let engine = FrontendRenderEngine::new();
        let mut buffer = PixelBuffer::new(32, 24);
        engine.render_tree(&root, &mut buffer, 1.0);
        assert_eq!(pixel(&buffer, 10, 8), [0, 255, 0, 255]);
        assert_eq!(pixel(&buffer, 30, 8), [0; 4]);
    }

    #[test]
    fn material_bounds_and_sampling_share_paint_coordinates() {
        let root = material_tree(
            "if (p.x < bounds.x + bounds.z / 2.0) return source.eval(p + float2(4, 0));\n\
             return half4(0);",
        );
        let engine = FrontendRenderEngine::new();
        let mut buffer = PixelBuffer::new(32, 24);
        engine.render_tree(&root, &mut buffer, 1.0);
        assert_eq!(pixel(&buffer, 4, 8), [0, 0, 255, 255]);
        assert_eq!(pixel(&buffer, 14, 8), [0; 4]);
    }

    fn material_input_tree(children: u64) -> WidgetNode {
        let node = |id, x, width| {
            let mut n = WidgetNode::new("box");
            n.id = id;
            n.set_render_source_scope("fixture".into());
            n.layout = LayoutRect {
                x,
                y: 0.0,
                width,
                height: 24.0,
            };
            n.computed_style.background_color = Color::WHITE;
            n
        };
        let mut root = node(1, 0.0, 256.0);
        for (i, name) in ["left", "right"].into_iter().enumerate() {
            let mut sample = node(2 + i as u64, 32.0 * i as f32, 24.0);
            sample
                .attributes
                .insert(Prop::Material, "return source.eval(p);".into());
            sample.attributes.insert(Prop::MaterialSource, name.into());
            let mut source = node(4 + i as u64, 128.0 + 48.0 * i as f32, 40.0);
            source.attributes.insert(Prop::RenderSource, name.into());
            for n in 0..children {
                source.children.push(node(
                    10 + children * i as u64 + n,
                    source.layout.x + (n % 32) as f32,
                    3.0,
                ));
            }
            root.children.push(sample);
            root.children.push(source);
        }
        root
    }

    fn two_material_inputs(children: u64) -> crate::display_list::RetainedDisplayList {
        let root = material_input_tree(children);
        let mut list = crate::display_list::RetainedDisplayList::default();
        list.update(&root, 256, 24, false, true);
        list
    }

    #[test]
    fn sparse_material_repaint_records_only_its_sampled_source() {
        let list = two_material_inputs(3);
        let engine = FrontendRenderEngine::new();
        let mut pixels = PixelBuffer::new(256, 24);
        let mut session = crate::PixelCanvasSession::new(&mut pixels);
        for (x, expected) in [(0, Some("left")), (32, Some("right")), (96, None)] {
            let damage = crate::DamageRect {
                x,
                y: 0,
                width: 8,
                height: 8,
            };
            let commands = list.select_paint_commands_for_rects(
                &[damage],
                crate::DisplayListRepaintPolicy::MinimalDamage,
            );
            engine.render_selected_display_list_for_module_in_session(
                &commands,
                &mut session,
                1.0,
                Some((x, 0, 8, 8)),
                None,
                None,
            );
            let captured: Vec<_> = session
                .render_sources
                .iter()
                .filter_map(|(key, value)| value.as_ref().map(|_| key.name.as_ref()))
                .collect();
            assert_eq!(
                captured,
                expected.into_iter().collect::<Vec<_>>(),
                "damage x={x}"
            );
        }
    }

    #[test]
    fn retained_material_damage_follows_changed_producer_descendants() {
        let mut tree = material_input_tree(1);
        let mut label = WidgetNode::new("box");
        label.id = 8;
        label.layout = LayoutRect {
            x: 96.0,
            y: 1.0,
            width: 8.0,
            height: 8.0,
        };
        label.computed_style.background_color = Color::WHITE;
        tree.children.push(label);
        let mut objects = crate::RenderObjectTree::default();
        objects.update(&tree);
        let mut list = crate::display_list::RetainedDisplayList::default();
        list.update(&tree, 256, 24, true, true);
        let engine = FrontendRenderEngine::new();
        let mut pixels = PixelBuffer::new(256, 24);
        let repaint = |list: &crate::display_list::RetainedDisplayList,
                       pixels: &mut PixelBuffer| {
            let rects = list.damage_rects();
            let commands = list.select_paint_commands_for_rects(
                rects,
                crate::DisplayListRepaintPolicy::MinimalDamage,
            );
            let clips: Vec<_> = rects
                .iter()
                .map(|r| (r.x, r.y, r.width, r.height))
                .collect();
            for &(x, y, w, h) in &clips {
                pixels.clear_rect(x, y, w, h, Color::TRANSPARENT);
            }
            engine.render_selected_display_list_regions_for_module(
                &commands, pixels, 1.0, &clips, None, None,
            );
        };
        repaint(&list, &mut pixels);
        for change in ["producer color", "producer position", "unrelated color"] {
            let source_changed = change != "unrelated color";
            list.mark_painted();
            let target = if source_changed {
                &mut tree.children[1].children[0]
            } else {
                &mut tree.children[4]
            };
            if change == "producer position" {
                target.layout.x += 8.0;
            } else {
                target.computed_style.background_color = Color::from_hex("#d04017").unwrap();
            }
            let dirty = objects.update(&tree);
            list.update_with_dirty_nodes(
                &tree,
                dirty,
                objects.dirty_node_ids(),
                256,
                24,
                false,
                true,
            );
            repaint(&list, &mut pixels);
            let mut reference = PixelBuffer::new(256, 24);
            engine.render_tree(&tree, &mut reference, 1.0);
            assert_eq!(
                pixels.get_pixel(0, 4),
                reference.get_pixel(0, 4),
                "producer's child must reach its consumer"
            );
            assert!(
                pixels.data() == reference.data(),
                "source_changed={source_changed}"
            );
            if !source_changed {
                assert!(
                    list.damage_rects()
                        .iter()
                        .all(|r| r.x >= 90 && r.right() <= 110),
                    "unrelated damage {:?}",
                    list.damage_rects()
                );
            }
        }
    }

    #[test]
    fn skipping_a_picture_preserves_the_named_input_pixel_budget() {
        let list = two_material_inputs(0);
        let engine = FrontendRenderEngine::new();
        let mut pixels = PixelBuffer::new(256, 24);
        let mut session = crate::PixelCanvasSession::new(&mut pixels);
        let damage = crate::DamageRect {
            x: 32,
            y: 0,
            width: 8,
            height: 8,
        };
        let commands = list.select_paint_commands_for_rects(
            &[damage],
            crate::DisplayListRepaintPolicy::MinimalDamage,
        );
        // Each declared source costs 40 × 24 × 67² pixels; only the first fits.
        engine.render_selected_display_list_for_module_in_session(
            &commands,
            &mut session,
            67.0,
            None,
            None,
            None,
        );
        let right = session
            .render_sources
            .iter()
            .find(|(key, _)| key.name.as_ref() == "right")
            .unwrap();
        assert!(right.1.is_none());
    }

    #[test]
    #[ignore = "release sparse material input workload"]
    fn sparse_material_input_cost() {
        let list = two_material_inputs(256);
        let engine = FrontendRenderEngine::new();
        let mut pixels = PixelBuffer::new(256, 24);
        let mut session = crate::PixelCanvasSession::new(&mut pixels);
        for x in [96, 0] {
            let damage = crate::DamageRect {
                x,
                y: 0,
                width: 8,
                height: 8,
            };
            let commands = list.select_paint_commands_for_rects(
                &[damage],
                crate::DisplayListRepaintPolicy::MinimalDamage,
            );
            let mut draw = || {
                engine.render_selected_display_list_for_module_in_session(
                    &commands,
                    &mut session,
                    1.0,
                    Some((x, 0, 8, 8)),
                    None,
                    None,
                )
            };
            draw();
            for _ in 0..3 {
                let start = std::time::Instant::now();
                for _ in 0..50 {
                    draw();
                }
                eprintln!(
                    "50 sparse material paints x={x}, two 256-child inputs: {:?}",
                    start.elapsed()
                );
            }
        }
    }

    #[test]
    fn named_material_source_is_sized_to_the_consumer_and_updates_disjoint_damage() {
        use crate::display_list::{DisplayListRepaintPolicy, RetainedDisplayList};

        let mut root = WidgetNode::new("box");
        root.id = 1;
        root.layout.width = 60.0;
        root.layout.height = 22.0;
        let mut consumer = WidgetNode::new("box");
        consumer.id = 2;
        consumer.set_render_source_scope("test".into());
        consumer.layout = LayoutRect { x: 30.0, y: 4.0, width: 20.0, height: 12.0 };
        consumer.attributes.insert(Prop::Material, "return source.eval(p);".into());
        consumer.attributes.insert(Prop::MaterialSource, "preview".into());
        consumer.computed_style.background_color = Color::from_hex("#00ff00").unwrap();
        let mut producer = WidgetNode::new("box");
        producer.id = 3;
        producer.set_render_source_scope("test".into());
        producer.layout = LayoutRect { x: 2.0, y: 4.0, width: 10.0, height: 8.0 };
        producer.attributes.insert(Prop::RenderSource, "preview".into());
        producer.computed_style.background_color = Color::from_hex("#ff0000").unwrap();
        root.children = vec![consumer, producer].into();

        let engine = FrontendRenderEngine::new();
        let mut list = RetainedDisplayList::default();
        let render = |list: &RetainedDisplayList| {
            let mut buffer = PixelBuffer::new(60, 22);
            let commands = list.select_paint_commands_for_rects(
                list.damage_rects(), DisplayListRepaintPolicy::MinimalDamage,
            );
            engine.render_selected_display_list_for_module(
                &commands, &mut buffer, 1.0, None, None, None,
            );
            buffer
        };
        list.update(&root, 60, 22, false, true);
        assert_eq!(pixel(&render(&list), 47, 13), [0, 0, 255, 255]);
        list.mark_painted();
        root.children[1].computed_style.background_color = Color::from_hex("#0000ff").unwrap();
        list.update(&root, 60, 22, false, true);
        assert!(list.damage_rects().iter().any(|rect| rect.x + rect.width >= 50));
        assert_eq!(pixel(&render(&list), 47, 13), [255, 0, 0, 255]);
        assert!(engine.painter_diagnostics().is_empty());

        list.mark_painted();
        root.children[1].set_render_source_scope("different-instance".into());
        list.update(&root, 60, 22, false, true);
        assert_eq!(pixel(&render(&list), 47, 13), [0, 255, 0, 255]);
        root.children[1].set_render_source_scope("test".into());

        // Renaming a source changes no producer pixels, but must retire its
        // old binding and repaint the consumer with its unmodified fill.
        list.mark_painted();
        root.children[1].attributes.insert(Prop::RenderSource, "renamed".into());
        list.update(&root, 60, 22, false, true);
        assert_eq!(pixel(&render(&list), 47, 13), [0, 255, 0, 255]);
        assert!(!engine.painter_diagnostics().is_empty());

        list.mark_painted();
        root.children[0].attributes.insert(Prop::RenderSource, "preview".into());
        list.update(&root, 60, 22, false, true);
        assert_eq!(pixel(&render(&list), 47, 13), [0, 255, 0, 255]);
    }
}
