use super::*;
use mesh_core_render::PixelBuffer;
use mesh_core_theme::Theme;

/// Input dispatch cost of pointer motion over a wide grid of buttons, without
/// the paint that follows a hover change. Run with
/// `cargo test -p mesh-core-frontend-runtime --lib pointer_motion_profile -- --ignored --nocapture`.
#[test]
#[ignore = "measurement, not a gate"]
fn pointer_motion_profile() {
    let theme = Theme::new("empty", "Empty");
    for rows in [5_u32, 50, 500] {
        let source = format!(
            r#"
<template><box class="host">{{#for row in rows key=row}}<box class="row">{{#for cell in cells key=cell}}<button class="cell" onclick={{function() end}}><text>{{cell}}</text></button>{{/for}}</box>{{/for}}</box></template>
<script lang="luau">
rows = {{}}
cells = {{}}
for i = 1, {rows} do rows[i] = i end
for i = 1, 10 do cells[i] = i end
</script>
<style>
.host {{ width: 1000px; height: {height}px; flex-direction: column; }}
.row {{ height: 20px; flex-shrink: 0; }}
.cell {{ width: 100px; height: 20px; flex-shrink: 0; }}
.cell:hover {{ background-color: #334455; }}
</style>
"#,
            height = rows * 20,
        );
        let height = rows * 20;
        let extent = SurfaceExtent::unpadded(1_000, height);
        let mut component = test_frontend_component(&source);
        Arc::make_mut(&mut component.settings)
            .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
        let mut pixels = PixelBuffer::new(1_000, height);
        let mut paint = |component: &mut FrontendSurfaceComponent| {
            component
                .paint_raster(&theme, extent, &mut pixels, 1.0)
                .unwrap();
        };
        paint(&mut component);
        paint(&mut component);
        fn count(node: &WidgetNode) -> usize {
            1 + node.children.iter().map(count).sum::<usize>()
        }
        let nodes = count(component.last_tree.as_ref().unwrap());
        let send = |component: &mut FrontendSurfaceComponent, input: ComponentInput| {
            let started = std::time::Instant::now();
            component
                .handle_input(&theme, 1_000, height, input)
                .unwrap();
            started.elapsed().as_secs_f64() * 1e6
        };
        let last_row = height as f32 - 10.0;
        for focused in [false, true] {
            if focused {
                for pressed in [true, false] {
                    send(
                        &mut component,
                        ComponentInput::PointerButton {
                            x: 950.0,
                            y: last_row,
                            button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
                            pressed,
                        },
                    );
                    paint(&mut component);
                }
                assert!(component.focused_key.is_some());
            }
            let median = |mut samples: Vec<f64>| {
                samples.sort_by(f64::total_cmp);
                samples[samples.len() / 2]
            };
            let at = |cell: u32, offset: f32| ComponentInput::PointerMove {
                x: (cell % 10) as f32 * 100.0 + 50.0 + offset,
                y: last_row,
            };
            // Motion inside one button, then across buttons with a painted
            // frame between moves, then across buttons before the frame.
            send(&mut component, at(0, 0.0));
            paint(&mut component);
            let within = median(
                (0..200)
                    .map(|step| send(&mut component, at(0, (step % 20) as f32)))
                    .collect(),
            );
            let across = median(
                (1..40)
                    .map(|step| {
                        let cost = send(&mut component, at(step, 0.0));
                        paint(&mut component);
                        cost
                    })
                    .collect(),
            );
            let unpainted = median(
                (1..100)
                    .map(|step| send(&mut component, at(step, 0.0)))
                    .collect(),
            );
            paint(&mut component);
            println!(
                "nodes={nodes} focused={focused}: within {within:.2} us, across {across:.2} us, before the frame {unpainted:.2} us"
            );
        }
    }
}
