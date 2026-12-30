use super::super::super::*;
use super::super::common::*;
use mesh_core_elements::layout::LayoutRect;
use mesh_core_elements::style::{BackgroundPaint, BoxShadow, Edges, StyleLinearGradient};
use mesh_core_elements::{Prop, WidgetNode};

const SIZE: u32 = 100;
const BOX: LayoutRect = LayoutRect {
    x: 30.0,
    y: 30.0,
    width: 40.0,
    height: 40.0,
};

fn red() -> Color {
    Color::from_hex("#ff0000").unwrap()
}

fn shape(attributes: &[(&str, &str)]) -> WidgetNode {
    let mut shape = node("shape", BOX, red());
    for (name, value) in attributes {
        shape.attributes.insert(*name, (*value).to_string());
    }
    shape
}

/// One of every primitive the painter draws, each asymmetric on both axes so
/// a mirrored or rotated paint differs from the upright one.
fn primitives() -> (tempfile::TempDir, Vec<(&'static str, WidgetNode)>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("quadrants.png");
    image::RgbaImage::from_fn(40, 40, |x, y| match (x < 20, y < 20) {
        (true, true) => image::Rgba([255, 0, 0, 255]),
        (false, true) => image::Rgba([0, 255, 0, 255]),
        (true, false) => image::Rgba([0, 0, 255, 255]),
        (false, false) => image::Rgba([255, 255, 0, 255]),
    })
    .save(&path)
    .unwrap();

    let mut gradient = node("box", BOX, Color::TRANSPARENT);
    gradient.computed_style.background_paint = BackgroundPaint::LinearGradient(StyleLinearGradient {
        from: red(),
        to: Color::from_hex("#0000ff").unwrap(),
    });
    gradient.computed_style.border_width = Edges {
        left: 8.0,
        ..Edges::zero()
    };
    gradient.computed_style.border_color = Color::from_hex("#00ff00").unwrap().into();

    let mut rounded = node("box", BOX, red());
    rounded.computed_style.border_radius.top_left = 18.0;

    let mut shadow = node("box", BOX, red());
    shadow.computed_style.box_shadow = BoxShadow {
        offset_x: 6.0,
        offset_y: 10.0,
        blur_radius: 0.0,
        spread_radius: 0.0,
        color: Color::from_hex("#0000ff").unwrap(),
        inset: false,
    };

    let mut text = text_node("L7", BOX.x, BOX.y, BOX.width, BOX.height, red());
    text.computed_style.font_size = 30.0;
    text.computed_style.line_height = 1.0;

    let mut picture = node("image", BOX, Color::TRANSPARENT);
    picture
        .attributes
        .insert(Prop::Src, path.to_string_lossy().into_owned());

    let mut bars = shape(&[("type", "bars"), ("values", "0.1,0.3,0.6,1")]);
    bars.computed_style.gap = 2.0;

    let mut stroked = shape(&[("type", "polyline"), ("points", "0,0 100,0 100,100")]);
    stroked.computed_style.background_color = Color::TRANSPARENT;
    stroked.computed_style.border_color = red().into();
    stroked.computed_style.border_width.top = 6.0;

    (
        dir,
        vec![
            ("gradient box with a left border", gradient),
            ("rounded box", rounded),
            ("box shadow", shadow),
            ("text", text),
            ("image", picture),
            ("bars", bars),
            ("sector", shape(&[("type", "sector"), ("start", "0"), ("end", "90")])),
            ("polygon", shape(&[("type", "polygon"), ("points", "0,0 100,0 0,100")])),
            ("polyline", stroked),
            ("path", shape(&[("type", "path"), ("d", "M0 0 H100 V30 H30 V100 H0 Z")])),
        ],
    )
}

fn paint(child: WidgetNode) -> PixelBuffer {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: SIZE as f32,
            height: SIZE as f32,
        },
        Color::TRANSPARENT,
    );
    root.children.push(child);
    let mut buffer = PixelBuffer::new(SIZE, SIZE);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);
    buffer
}

/// Pixels of `painted` that differ visibly from `expected` read through `map`.
fn differing(
    painted: &PixelBuffer,
    expected: &PixelBuffer,
    map: impl Fn(u32, u32) -> (u32, u32),
) -> usize {
    let far = |a: u8, b: u8| a.abs_diff(b) > 96;
    (0..SIZE)
        .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let (source_x, source_y) = map(x, y);
            let (a, b) = (pixel(painted, x, y), pixel(expected, source_x, source_y));
            far(a.r, b.r) || far(a.g, b.g) || far(a.b, b.b) || far(a.a, b.a)
        })
        .count()
}

#[test]
fn every_primitive_paints_mirrored_and_rotated_like_its_upright_pixels() {
    let (_fixture, primitives) = primitives();
    let last = SIZE - 1;
    type Map = fn(u32, u32, u32) -> (u32, u32);
    let cases: [(&str, f32, f32, f32, Map); 5] = [
        ("scaleY(-1)", 1.0, -1.0, 0.0, |x, y, last| (x, last - y)),
        ("scaleX(-1)", -1.0, 1.0, 0.0, |x, y, last| (last - x, y)),
        ("scale(-1)", -1.0, -1.0, 0.0, |x, y, last| (last - x, last - y)),
        ("rotate(180deg)", 1.0, 1.0, std::f32::consts::PI, |x, y, last| (last - x, last - y)),
        ("rotate(90deg)", 1.0, 1.0, std::f32::consts::FRAC_PI_2, |x, y, last| (y, last - x)),
    ];
    for (name, primitive) in primitives {
        let upright = paint(primitive.clone());
        for (transform, scale_x, scale_y, rotation, map) in cases {
            let mut transformed = primitive.clone();
            transformed.computed_style.transform.scale_x = scale_x;
            transformed.computed_style.transform.scale_y = scale_y;
            transformed.computed_style.transform.rotation = rotation;
            let painted = paint(transformed);
            let moved = differing(&painted, &upright, |x, y| (x, y));
            let off = differing(&painted, &upright, |x, y| map(x, y, last));
            assert!(moved >= 40, "{name} under {transform} did not move: {moved} px");
            assert!(
                off * 4 <= moved,
                "{name} under {transform}: {off} px differ from the transformed upright paint, \
                 {moved} px from the upright one"
            );
        }
    }
}

#[test]
fn a_zero_scale_paints_nothing_for_every_primitive() {
    let (_fixture, primitives) = primitives();
    for (name, primitive) in primitives {
        for (scale_x, scale_y) in [(0.0, 0.0), (0.0, 1.0), (1.0, 0.0), (-1.0, 0.0)] {
            let mut collapsed = primitive.clone();
            collapsed.computed_style.transform.scale_x = scale_x;
            collapsed.computed_style.transform.scale_y = scale_y;
            let painted = paint(collapsed);
            assert!(
                painted.data().iter().all(|&byte| byte == 0),
                "{name} under scale({scale_x}, {scale_y}) painted pixels"
            );
        }
    }
}
