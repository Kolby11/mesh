use super::super::super::*;
use super::super::common::*;
use mesh_core_elements::style::{
    BackgroundRepeat, BackgroundSize, Corners, GradientGeometry, GradientStop, StyleGradient,
};

const RED: Color = Color { r: 255, g: 0, b: 0, a: 255 };
const BLUE: Color = Color { r: 0, g: 0, b: 255, a: 255 };

/// Left half red, right half blue, with a hard edge.
fn split_gradient() -> StyleGradient {
    StyleGradient {
        geometry: GradientGeometry::Linear { angle_degrees: 90.0 },
        stops: [(RED, 0.0), (RED, 0.5), (BLUE, 0.5), (BLUE, 1.0)]
            .into_iter()
            .map(|(color, position)| GradientStop { color, position })
            .collect(),
        interpolation: None,
    }
}

fn solid_gradient() -> StyleGradient {
    StyleGradient {
        geometry: GradientGeometry::Linear { angle_degrees: 180.0 },
        stops: vec![
            GradientStop { color: RED, position: 0.0 },
            GradientStop { color: RED, position: 1.0 },
        ],
        interpolation: None,
    }
}

fn paint_tiles(
    source: TiledBackgroundSource,
    size: &str,
    repeat: &str,
    (width, height): (i32, i32),
    radii: Corners,
) -> PixelBuffer {
    let mut buffer = PixelBuffer::new(width as u32, height as u32);
    let mut diagnostics = Vec::new();
    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[PainterCommand::DrawTiledBackground {
            background: TiledBackground {
                source,
                size: BackgroundSize::from_css(size).unwrap(),
                repeat: BackgroundRepeat::from_css(repeat).unwrap(),
                scale: 1.0,
                alpha: 255,
            },
            rect: ClipRect { x: 0, y: 0, width, height },
            radii,
            clip: full_clip(width, height),
        }],
        &mut diagnostics,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    buffer
}

fn reddish(color: Color) -> bool {
    color.a > 200 && color.r > 200 && color.b < 60
}

fn bluish(color: Color) -> bool {
    color.a > 200 && color.b > 200 && color.r < 60
}

#[test]
fn repeat_x_tiles_a_sized_gradient_across_and_not_down() {
    let buffer = paint_tiles(
        TiledBackgroundSource::Gradient(split_gradient()),
        "10px 10px",
        "repeat-x",
        (40, 20),
        Corners::zero(),
    );
    for x in [2, 12, 22, 32] {
        assert!(reddish(pixel(&buffer, x, 5)), "x={x}: {:?}", pixel(&buffer, x, 5));
        assert!(bluish(pixel(&buffer, x + 5, 5)), "x={}", x + 5);
    }
    assert_eq!(pixel(&buffer, 2, 15), Color::TRANSPARENT);
}

#[test]
fn repeat_y_and_no_repeat_leave_the_rest_of_the_box_clear() {
    let solid = || TiledBackgroundSource::Gradient(solid_gradient());
    let down = paint_tiles(solid(), "10px 10px", "repeat-y", (30, 30), Corners::zero());
    assert!(reddish(pixel(&down, 5, 5)));
    assert!(reddish(pixel(&down, 5, 25)));
    assert_eq!(pixel(&down, 25, 5), Color::TRANSPARENT);

    let once = paint_tiles(solid(), "10px 10px", "no-repeat", (30, 30), Corners::zero());
    assert!(reddish(pixel(&once, 5, 5)));
    assert_eq!(pixel(&once, 15, 5), Color::TRANSPARENT);
    assert_eq!(pixel(&once, 5, 15), Color::TRANSPARENT);
}

#[test]
fn space_puts_the_leftover_between_whole_tiles() {
    // Three 3px tiles across 11px leave two 1px gaps, at x = 3 and x = 7.
    let buffer = paint_tiles(
        TiledBackgroundSource::Gradient(solid_gradient()),
        "3px 100%",
        "space no-repeat",
        (11, 4),
        Corners::zero(),
    );
    for x in [0, 2, 4, 6, 8, 10] {
        assert!(reddish(pixel(&buffer, x, 1)), "x={x}");
    }
    for x in [3, 7] {
        assert_eq!(pixel(&buffer, x, 1), Color::TRANSPARENT, "x={x}");
    }
}

#[test]
fn round_stretches_tiles_to_a_whole_number() {
    // 4px tiles across 10px: `repeat` puts x = 3.5 in the first tile's blue
    // half; `round` makes three 3.33px tiles, so it falls in the second
    // tile's red half.
    let gradient = || TiledBackgroundSource::Gradient(split_gradient());
    // A fractional tile is resampled, so its band edges blend.
    let repeated = paint_tiles(gradient(), "4px 100%", "repeat", (10, 4), Corners::zero());
    let sample = pixel(&repeated, 3, 1);
    assert!(u16::from(sample.b) > 2 * u16::from(sample.r), "{sample:?}");
    let rounded = paint_tiles(gradient(), "4px 100%", "round", (10, 4), Corners::zero());
    let sample = pixel(&rounded, 3, 1);
    assert!(u16::from(sample.r) > 2 * u16::from(sample.b), "{sample:?}");
}

#[test]
fn an_auto_sized_image_tiles_at_its_own_size() {
    let (_fixture, path) = write_effect_test_image("background-tiles.png");
    let buffer = paint_tiles(
        TiledBackgroundSource::Image(PainterImage {
            source: PainterImageSource::Path(path),
        }),
        "auto",
        "repeat",
        (8, 3),
        Corners::zero(),
    );
    for y in 0..3 {
        for x in [0, 2, 4, 6] {
            let left = pixel(&buffer, x, y);
            let right = pixel(&buffer, x + 1, y);
            assert!(left.r > left.g && left.a > 200, "({x}, {y}) {left:?}");
            assert!(right.g > right.r && right.a > 200, "({}, {y}) {right:?}", x + 1);
        }
    }
}

#[test]
fn tiles_stay_inside_the_rounded_box() {
    let buffer = paint_tiles(
        TiledBackgroundSource::Gradient(solid_gradient()),
        "5px 5px",
        "repeat",
        (20, 20),
        Corners::all(8.0),
    );
    assert_eq!(pixel(&buffer, 0, 0).a, 0);
    assert!(reddish(pixel(&buffer, 10, 10)));
}

#[test]
fn a_tile_covering_the_box_draws_untiled() {
    let tiled = paint_tiles(
        TiledBackgroundSource::Gradient(split_gradient()),
        "100% 100%",
        "no-repeat",
        (12, 4),
        Corners::zero(),
    );
    let mut untiled = PixelBuffer::new(12, 4);
    SkiaPaintBackend.execute_commands(
        &mut untiled,
        &[PainterCommand::DrawGradient {
            gradient: split_gradient(),
            rect: ClipRect { x: 0, y: 0, width: 12, height: 4 },
            radii: Corners::zero(),
            clip: full_clip(12, 4),
        }],
        &mut Vec::new(),
    );
    for x in 0..12 {
        assert_eq!(pixel(&tiled, x, 1), pixel(&untiled, x, 1), "x={x}");
    }
}

#[test]
fn only_backgrounds_that_do_not_cover_the_box_lower_to_tiles() {
    use mesh_core_elements::style::{BackgroundPaint, StyleImageSource, StyleLinearGradient};
    let classes = |paint: BackgroundPaint, size: &str, repeat: &str| {
        let mut commands = Vec::new();
        crate::surface::painter::tree::push_background_paint_command(
            &mut commands,
            &paint,
            crate::surface::painter::tree::BackgroundTiling {
                size: BackgroundSize::from_css(size).unwrap(),
                repeat: BackgroundRepeat::from_css(repeat).unwrap(),
                scale: 2.0,
            },
            255,
            ClipRect { x: 0, y: 0, width: 40, height: 20 },
            Corners::zero(),
            full_clip(40, 20),
        );
        painter_command_classes(&commands)
    };
    let legacy = || {
        BackgroundPaint::LinearGradient(StyleLinearGradient { from: RED, to: BLUE })
    };
    let image = || BackgroundPaint::Image(StyleImageSource { path: "/tmp/x.png".into() });
    assert_eq!(classes(legacy(), "auto", "repeat"), ["draw_linear_gradient"]);
    assert_eq!(classes(legacy(), "cover", "no-repeat"), ["draw_linear_gradient"]);
    assert_eq!(classes(legacy(), "50% 100%", "repeat"), ["draw_tiled_background"]);
    assert_eq!(classes(legacy(), "4px", "round"), ["draw_tiled_background"]);
    assert_eq!(classes(image(), "100% 100%", "repeat"), ["draw_image"]);
    assert_eq!(classes(image(), "20px 10px", "repeat"), ["draw_image"]);
    assert_eq!(classes(image(), "auto", "repeat"), ["draw_tiled_background"]);
    assert_eq!(classes(image(), "cover", "repeat"), ["draw_tiled_background"]);
}
