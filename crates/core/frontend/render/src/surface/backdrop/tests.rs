use super::*;
use std::time::{Duration, Instant};

thread_local! {
    static REFERENCE_EFFECT: RuntimeEffect = RuntimeEffect::make_for_shader(include_str!("reference.sksl"), None).unwrap();
}

fn reference_lens_shader(
    rect: Rect,
    radii: Corners,
    filter: VisualFilter,
    backdrop: Shader,
) -> Option<Shader> {
    let uniforms = [
        rect.left,
        rect.top,
        rect.width(),
        rect.height(),
        radii.top_left,
        radii.top_right,
        radii.bottom_right,
        radii.bottom_left,
        filter.refract_depth,
        filter.refract_edge,
        filter.dispersion,
        rim_width_for_edge(filter.refract_edge),
        filter.refract_curve,
        filter.reflection,
    ];
    let bytes: Vec<u8> = uniforms
        .iter()
        .flat_map(|value| value.to_ne_bytes())
        .collect();
    REFERENCE_EFFECT.with(|effect| {
        effect.make_shader(Data::new_copy(&bytes), &[ChildPtr::Shader(backdrop)], None)
    })
}

fn source() -> BackdropSource {
    let mut surface = surfaces::raster_n32_premul((128, 64)).unwrap();
    surface.canvas().clear(skia_safe::Color::TRANSPARENT);
    for x in 0..128 {
        let mut paint = Paint::default();
        paint.set_color(skia_safe::Color::from_argb(
            100 + x as u8,
            (x * 2) as u8,
            170,
            255 - x as u8,
        ));
        surface
            .canvas()
            .draw_rect(Rect::from_xywh(x as f32, 0.0, 1.0, 64.0), &paint);
    }
    BackdropSource {
        path: PathBuf::new(),
        fingerprint: None,
        pixels: SourcePixels::resident(surface.image_snapshot()),
        prepared: Mutex::new(Vec::new()),
        samples_as_premul: OnceLock::new(),
    }
}

fn backdrop(image: &skia_safe::Image, origin: (f32, f32)) -> Shader {
    image
        .to_shader(
            (TileMode::Clamp, TileMode::Clamp),
            SamplingOptions::new(FilterMode::Linear, MipmapMode::None),
            &Matrix::translate((-origin.0, -origin.1)),
        )
        .unwrap()
}

fn pixels(surface: &mut skia_safe::Surface) -> Vec<u8> {
    let info = surface.image_info();
    let mut pixels = vec![0; info.compute_min_byte_size()];
    assert!(surface.read_pixels(&info, &mut pixels, info.min_row_bytes(), (0, 0)));
    pixels
}

#[test]
fn rgb_wallpaper_matches_decoded_pixels_at_odd_widths() {
    let source = image::RgbImage::from_fn(37, 13, |x, y| {
        image::Rgb([(x * 7) as u8, (y * 19) as u8, (x ^ y) as u8])
    });
    for format in [image::ImageFormat::Png, image::ImageFormat::Jpeg] {
        let mut encoded = std::io::Cursor::new(Vec::new());
        source.write_to(&mut encoded, format).unwrap();
        let data = encoded.into_inner();
        let expected = image::load_from_memory_with_format(&data, format)
            .unwrap()
            .into_rgba8();
        let actual = decode(&data, format).unwrap();
        assert_eq!(actual.alpha_type(), AlphaType::Opaque);
        assert_eq!(actual.color_type(), ColorType::RGBA8888);
        assert_eq!(actual.dimensions(), (37, 13).into());
        let pixels = actual.peek_pixels().unwrap();
        for (row, reference) in pixels
            .bytes()
            .unwrap()
            .chunks(pixels.row_bytes())
            .zip(expected.rows())
        {
            let rgba = reference.flat_map(|p| p.0).collect::<Vec<_>>();
            assert_eq!(&row[..rgba.len()], rgba);
        }
    }
}

#[test]
#[ignore = "compares RGB wallpaper conversion with the full intermediate raster"]
fn rgb_wallpaper_conversion_cost() {
    let source = image::RgbImage::from_fn(3840, 2400, |x, y| {
        image::Rgb([x as u8, y as u8, (x ^ y) as u8])
    });
    let info = ImageInfo::new((3840, 2400), ColorType::RGBA8888, AlphaType::Opaque, None);
    for iteration in 0..12 {
        let rgb = source.clone();
        let direct = (iteration / 2 + iteration) % 2 == 0;
        let start = Instant::now();
        let image = if direct {
            let image = super::super::buffer::rgb_raster(&rgb, AlphaType::Opaque).unwrap();
            drop(rgb);
            image
        } else {
            let rgba = image::DynamicImage::ImageRgb8(rgb).into_rgba8();
            images::raster_from_data(&info, Data::new_copy(rgba.as_raw()), 3840 * 4).unwrap()
        };
        let elapsed = start.elapsed();
        assert_eq!(image.dimensions(), (3840, 2400).into());
        eprintln!("direct={direct} conversion={elapsed:?}");
    }
}

#[test]
fn replacing_a_wallpaper_refreshes_its_prepared_images() {
    let _guard = crate::resource_state_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wallpaper.png");
    let stage = dir.path().join("replacement.png");
    let install = |rgb| {
        image::RgbaImage::from_pixel(8, 8, image::Rgba(rgb))
            .save(&stage)
            .unwrap();
        std::fs::rename(&stage, &path).unwrap();
        set_backdrop_image(Some(&path)).unwrap();
        SOURCE.lock().unwrap().as_ref().unwrap().clone()
    };
    let red = install([255, 0, 0, 255]);
    let first = red.prepared(32, 24, 6.0).unwrap();
    set_backdrop_image(Some(&path)).unwrap();
    let unchanged = SOURCE.lock().unwrap().as_ref().unwrap().clone();
    assert_eq!(
        first.unique_id(),
        unchanged.prepared(32, 24, 6.0).unwrap().unique_id()
    );
    let blue = install([0, 0, 255, 255]);
    let second = blue.prepared(32, 24, 6.0).unwrap();
    assert_ne!(first.unique_id(), second.unique_id());
    assert_eq!(
        first.peek_pixels().unwrap().get_color((16, 12)),
        skia_safe::Color::RED
    );
    assert_eq!(
        second.peek_pixels().unwrap().get_color((16, 12)),
        skia_safe::Color::BLUE
    );
    std::fs::write(&path, b"incomplete").unwrap();
    assert!(set_backdrop_image(Some(&path)).is_err());
    assert!(Arc::ptr_eq(SOURCE.lock().unwrap().as_ref().unwrap(), &blue));
    set_backdrop_image(None).unwrap();
}

#[test]
fn plain_wallpaper_reuses_source_pixels_and_preserves_cover_fit() {
    let rect = Rect::from_wh(96.0, 48.0);
    for output in [(114, 59), (160, 90)] {
        let mut source = source();
        source.pixels =
            SourcePixels::resident(source.pixels.image().unwrap().with_default_mipmaps().unwrap());
        let origin = (12.0, 8.0);
        let mut direct = surfaces::raster_n32_premul((96, 48)).unwrap();
        direct.canvas().clear(skia_safe::Color::TRANSPARENT);
        assert!(source.draw_plain(direct.canvas(), rect, output, origin));
        assert!(source.prepared.lock().unwrap().is_empty());

        let prepared = source.prepared(output.0, output.1, 0.0).unwrap();
        let mut reference = surfaces::raster_n32_premul((96, 48)).unwrap();
        reference.canvas().clear(skia_safe::Color::TRANSPARENT);
        draw_shader(
            reference.canvas(),
            rect,
            Corners::zero(),
            backdrop(&prepared, origin),
        );
        let max_error = pixels(&mut direct)
            .into_iter()
            .zip(pixels(&mut reference))
            .map(|(direct, prepared)| direct.abs_diff(prepared))
            .max()
            .unwrap();
        assert!(max_error <= 1, "{output:?}: {max_error}");

        assert!(!source.draw_plain(direct.canvas(), rect, (100, 50), (0.0, 0.0)));
        assert!(!source.draw_plain(direct.canvas(), rect, output, (0.5, 0.0)));
        direct.canvas().scale((1.3, 1.3));
        assert!(!source.draw_plain(direct.canvas(), rect, output, origin));
    }
}

#[test]
fn unrefracted_backdrop_matches_lens_pixels() {
    let source = source();
    for blur in [0.0, 6.0] {
        let image = source.prepared(160, 90, blur).unwrap();
        for origin in [(0.0, 0.0), (27.5, 13.25), (-12.0, -7.0)] {
            for radii in [
                Corners::zero(),
                Corners {
                    top_left: 6.0,
                    top_right: 11.0,
                    bottom_right: 3.0,
                    bottom_left: 17.0,
                },
            ] {
                let mut reference = surfaces::raster_n32_premul((96, 64)).unwrap();
                let mut optimized = surfaces::raster_n32_premul((96, 64)).unwrap();
                reference.canvas().clear(skia_safe::Color::TRANSPARENT);
                optimized.canvas().clear(skia_safe::Color::TRANSPARENT);
                let rect = Rect::from_xywh(3.25, 4.5, 88.0, 51.0);
                let filter = VisualFilter {
                    refract: true,
                    blur_radius: blur,
                    ..VisualFilter::NONE
                };
                let lens =
                    reference_lens_shader(rect, radii, filter, backdrop(&image, origin)).unwrap();
                draw_shader(reference.canvas(), rect, radii, lens);
                assert!(draw_backdrop(
                    optimized.canvas(),
                    rect,
                    radii,
                    filter,
                    backdrop(&image, origin)
                ));
                let before = pixels(&mut reference);
                let after = pixels(&mut optimized);
                let max_error = before
                    .iter()
                    .zip(&after)
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap();
                assert!(
                    max_error <= 1,
                    "max channel error={max_error}, blur={blur}, origin={origin:?}, radii={radii:?}"
                );
            }
        }
    }
}

#[test]
fn dispersion_preserves_translucent_lens_coverage() {
    let source = source();
    let rect = Rect::from_wh(128.0, 64.0);
    let render = |dispersion| {
        let mut target = surfaces::raster_n32_premul((128, 64)).unwrap();
        target.canvas().clear(skia_safe::Color::TRANSPARENT);
        let filter = VisualFilter {
            refract: true,
            refract_edge: 8.0,
            refract_depth: 12.0,
            dispersion,
            ..VisualFilter::NONE
        };
        assert!(draw_backdrop(
            target.canvas(),
            rect,
            Corners::all(8.0),
            filter,
            backdrop(&source.pixels.image().unwrap(), (0.0, 0.0))
        ));
        pixels(&mut target)
    };
    let center = (32 * 128 + 64) * 4;
    let plain = render(0.0);
    assert_eq!(plain[center + 3], 164);
    let dispersed = render(4.0);
    assert_eq!(dispersed[center..center + 4], plain[center..center + 4]);
    for (before, after) in plain.chunks_exact(4).zip(dispersed.chunks_exact(4)) {
        assert_eq!(before[3], after[3]);
        assert!(after[..3].iter().all(|&channel| channel <= after[3]));
    }
}

#[test]
fn lens_effects_keep_the_reference_pixels() {
    let source = source();
    let image = source.prepared(160, 90, 6.0).unwrap();
    for (edge, depth, dispersion, curve, reflection) in [
        (12.0, 18.0, 3.0, VisualFilter::SQUIRCLE, 0.0),
        (12.0, 18.0, 3.0, VisualFilter::CIRCLE, 0.0),
        (12.0, 18.0, 3.0, VisualFilter::CIRCLE, 0.7),
        (12.0, 18.0, 0.0, VisualFilter::SQUIRCLE, 0.0),
        (12.0, 0.0, 0.0, VisualFilter::SQUIRCLE, 0.0),
        (0.0, 0.0, 3.0, VisualFilter::SQUIRCLE, 0.0),
    ] {
        let mut reference = surfaces::raster_n32_premul((96, 64)).unwrap();
        let mut optimized = surfaces::raster_n32_premul((96, 64)).unwrap();
        reference.canvas().clear(skia_safe::Color::TRANSPARENT);
        optimized.canvas().clear(skia_safe::Color::TRANSPARENT);
        let rect = Rect::from_xywh(4.0, 4.0, 88.0, 56.0);
        let radii = Corners::all(16.0);
        let filter = VisualFilter {
            refract: true,
            refract_depth: depth,
            refract_edge: edge,
            refract_curve: curve,
            reflection,
            dispersion,
            ..VisualFilter::NONE
        };
        draw_shader(
            reference.canvas(),
            rect,
            radii,
            reference_lens_shader(rect, radii, filter, backdrop(&image, (0.0, 0.0))).unwrap(),
        );
        assert!(draw_backdrop(
            optimized.canvas(),
            rect,
            radii,
            filter,
            backdrop(&image, (0.0, 0.0))
        ));
        let actual = pixels(&mut optimized);
        let reference_pixels = pixels(&mut reference);
        if edge > 0.0 {
            // The specular exponent amplifies the last bit between the closed
            // form and the reference's `refract()`: a few lit channels round
            // one level apart.
            let apart = |level| {
                reference_pixels
                    .iter()
                    .zip(&actual)
                    .filter(|(a, b)| a.abs_diff(**b) > level)
                    .count()
            };
            assert_eq!(apart(1), 0);
            assert!(apart(0) * 200 < actual.len(), "{} channels differ", apart(0));
        } else {
            let mut plain = surfaces::raster_n32_premul((96, 64)).unwrap();
            plain.canvas().clear(skia_safe::Color::TRANSPARENT);
            draw_shader(plain.canvas(), rect, radii, backdrop(&image, (0.0, 0.0)));
            assert_eq!(pixels(&mut plain), actual);
            // The native image shader and runtime lens differ by one rounding level.
            assert!(reference_pixels.iter().zip(actual).all(|(a, b)| a.abs_diff(b) <= 1));
        }
    }
}

#[test]
fn a_circle_bezel_bends_across_its_width_where_a_squircle_stays_flat() {
    let mut ramp = surfaces::raster_n32_premul((96, 64)).unwrap();
    for x in 0..96 {
        let mut paint = Paint::default();
        paint.set_color(skia_safe::Color::from_rgb((x * 2) as u8, 0, 0));
        ramp.canvas()
            .draw_rect(Rect::from_xywh(x as f32, 0.0, 1.0, 64.0), &paint);
    }
    let image = ramp.image_snapshot();
    let rect = Rect::from_xywh(4.0, 4.0, 88.0, 56.0);
    let radii = Corners::all(16.0);
    // Unlit, so the red channel measures only the horizontal displacement
    // across an opaque ramp of two levels per pixel.
    let red_at_mid_bezel = |curve: f32| {
        let uniforms = [
            rect.left,
            rect.top,
            rect.width(),
            rect.height(),
            16.0,
            16.0,
            16.0,
            16.0,
            18.0,
            12.0,
            0.0,
            0.0,
            curve,
            0.0,
        ];
        let bytes: Vec<u8> = uniforms.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let lens = REFERENCE_EFFECT.with(|effect| {
            effect.make_shader(
                Data::new_copy(&bytes),
                &[ChildPtr::Shader(backdrop(&image, (0.0, 0.0)))],
                None,
            )
        });
        let mut surface = surfaces::raster_n32_premul((96, 64)).unwrap();
        surface.canvas().clear(skia_safe::Color::TRANSPARENT);
        draw_shader(surface.canvas(), rect, radii, lens.unwrap());
        // Six pixels into the 12 px left bezel, on the vertical centre.
        pixels(&mut surface)[(32 * 96 + 10) * 4 + 2]
    };
    let mut plain = surfaces::raster_n32_premul((96, 64)).unwrap();
    plain.canvas().clear(skia_safe::Color::TRANSPARENT);
    draw_shader(plain.canvas(), rect, radii, backdrop(&image, (0.0, 0.0)));
    let flat = pixels(&mut plain)[(32 * 96 + 10) * 4 + 2];
    let squircle = red_at_mid_bezel(VisualFilter::SQUIRCLE).abs_diff(flat);
    let circle = red_at_mid_bezel(VisualFilter::CIRCLE).abs_diff(flat);
    // About 1.6 px against 5.9 px of displacement.
    assert!(squircle <= 4, "squircle moved {squircle} levels");
    assert!(circle >= 9, "circle moved {circle} levels");
}

#[test]
fn glass_tone_dims_light_backdrops_and_keeps_dark_ones() {
    let luma = |c: skia_safe::Color| {
        0.2126 * f32::from(c.r()) + 0.7152 * f32::from(c.g()) + 0.0722 * f32::from(c.b())
    };
    let tone = |color: skia_safe::Color| {
        let mut surface = surfaces::raster_n32_premul((1, 1)).unwrap();
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.set_color_filter(glass_tone(VisualFilter::NONE));
        surface.canvas().draw_paint(&paint);
        let p = pixels(&mut surface);
        skia_safe::Color::from_argb(p[3], p[2], p[1], p[0])
    };
    let sky = skia_safe::Color::from_rgb(196, 214, 232);
    let toned = tone(sky);
    assert!(luma(toned) < 150.0, "sky stayed at {}", luma(toned));
    let forest = skia_safe::Color::from_rgb(30, 52, 36);
    let toned = tone(forest);
    assert!(
        (luma(toned) - luma(forest) * 1.08).abs() < 3.0,
        "dark content only gains the vibrancy lift: {} from {}",
        luma(toned),
        luma(forest)
    );
}

/// A wallpaper lens that declares `saturate()` or `brightness()` uses them in
/// place of its default lift; the one it leaves out keeps its default.
#[test]
fn declared_saturate_and_brightness_replace_the_lens_defaults() {
    let tone = |filter: VisualFilter| {
        let mut surface = surfaces::raster_n32_premul((1, 1)).unwrap();
        let mut paint = Paint::default();
        paint.set_color(skia_safe::Color::from_rgb(40, 110, 100));
        paint.set_color_filter(glass_tone(filter));
        surface.canvas().draw_paint(&paint);
        let p = pixels(&mut surface);
        [p[2], p[1], p[0]]
    };
    let declared = |saturate, brightness| VisualFilter {
        saturate,
        brightness,
        ..VisualFilter::NONE
    };
    assert_eq!(
        tone(VisualFilter::NONE),
        tone(declared(Some(1.5), Some(1.08)))
    );
    // Rec. 709 luma of the source is 94.
    let [r, g, b] = tone(declared(Some(0.0), Some(1.0)));
    assert!(
        r.abs_diff(94) <= 1 && g.abs_diff(94) <= 1 && b.abs_diff(94) <= 1,
        "{r} {g} {b}"
    );
    let [r, g, b] = tone(declared(Some(1.0), Some(0.5)));
    assert!(
        r.abs_diff(20) <= 1 && g.abs_diff(55) <= 1 && b.abs_diff(50) <= 1,
        "{r} {g} {b}"
    );
    // Brightness alone keeps the default saturation lift.
    let [r, g, _] = tone(declared(None, Some(1.0)));
    assert!(g - r > 110 - 40, "{r} {g}");
    assert_eq!(
        tone(declared(None, Some(1.0))),
        tone(declared(Some(1.5), Some(1.0)))
    );
}

#[test]
#[ignore = "release zero-displacement dispersion profile"]
fn zero_displacement_dispersion_profile() {
    assert!(!cfg!(debug_assertions));
    let image = source().prepared(1920, 1080, 6.0).unwrap();
    let filter = VisualFilter {
        refract: true,
        refract_depth: 20.0,
        dispersion: 4.0,
        ..VisualFilter::NONE
    };
    let size = (360, 240);
    let rect = Rect::from_wh(size.0 as f32, size.1 as f32);
    let radii = Corners::all(12.0);
    let mut surface = surfaces::raster_n32_premul(size).unwrap();
    let mut time = |optimized, frames| {
        let start = Instant::now();
        for _ in 0..frames {
            let canvas = surface.canvas();
            let shader = backdrop(&image, (0.0, 0.0));
            if optimized {
                assert!(draw_backdrop(canvas, rect, radii, filter, shader));
            } else {
                assert!(draw_lens(
                    canvas,
                    rect,
                    radii,
                    filter,
                    shader,
                    flat_lens_interior(canvas, rect, radii, filter)
                ));
            }
        }
        start.elapsed()
    };
    time(false, 2);
    time(true, 2);
    for run in 0..3 {
        for optimized in [run % 2 == 0, run % 2 != 0] {
            eprintln!(
                "zero displacement 360x240 frames=20 run={run} direct={optimized} elapsed={:?}",
                time(optimized, 20)
            );
        }
    }
}

#[test]
fn grain_interior_matches_the_full_lens() {
    let source = source();
    let rect = Rect::from_xywh(4.0, 3.0, 118.0, 56.0);
    let radii = Corners::all(13.0);
    for edge in [0.0, 8.0] {
        let filter = VisualFilter {
            grain: 0.18,
            refract_depth: 20.0,
            refract_edge: edge,
            dispersion: 4.0,
            ..VisualFilter::NONE
        };
        for offset in [0.0, 0.25, 0.5, 0.75] {
            let render = |split: bool| {
                let mut target = surfaces::raster_n32_premul((128, 64)).unwrap();
                let canvas = target.canvas();
                canvas.clear(skia_safe::Color::TRANSPARENT);
                canvas.translate((offset, offset));
                let shader = backdrop(&source.pixels.image().unwrap(), (2.5, 1.25));
                if split {
                    assert!(draw_backdrop(canvas, rect, radii, filter, shader));
                } else {
                    assert!(draw_lens(canvas, rect, radii, filter, shader, None));
                }
                pixels(&mut target)
            };
            let full = render(false);
            let split = render(true);
            let worst = full
                .iter()
                .zip(split)
                .map(|(a, b)| a.abs_diff(b))
                .max()
                .unwrap();
            assert!(worst <= 1, "edge {edge}, offset {offset}, worst {worst}");
        }
    }
}

#[test]
#[ignore = "release grain interior raster profile"]
fn grain_interior_profile() {
    assert!(!cfg!(debug_assertions));
    let image = source().prepared(1920, 1080, 6.0).unwrap();
    for (size, edge) in [
        ((180, 40), 10.0),
        ((360, 240), 10.0),
        ((1280, 720), 10.0),
        ((360, 240), 0.0),
    ] {
        let rect = Rect::from_wh(size.0 as f32, size.1 as f32);
        let radii = Corners::all(12.0);
        let filter = VisualFilter {
            refract_depth: 20.0,
            refract_edge: edge,
            dispersion: 4.0,
            grain: 0.18,
            ..VisualFilter::NONE
        };
        let mut target = surfaces::raster_n32_premul(size).unwrap();
        let mut time = |split: bool, frames| {
            let start = Instant::now();
            let canvas = target.canvas();
            for _ in 0..frames {
                let shader = backdrop(&image, (2.5, 1.25));
                if split {
                    assert!(draw_backdrop(canvas, rect, radii, filter, shader));
                } else {
                    assert!(draw_lens(canvas, rect, radii, filter, shader, None));
                }
            }
            start.elapsed()
        };
        time(false, 2);
        time(true, 2);
        for run in 0..3 {
            for split in [run % 2 == 0, run % 2 != 0] {
                eprintln!(
                    "CPU glass grain {size:?} edge={edge} split={split} frames=5 total={:?}",
                    time(split, 5)
                );
            }
        }
    }
}

#[cfg(feature = "renderer-gpu")]
fn gpu_context() -> Option<crate::gpu::GpuContext> {
    match crate::gpu::GpuContext::headless() {
        Ok(context) => Some(context),
        Err(error) if std::env::var_os("MESH_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: {error}");
            None
        }
        Err(error) => panic!("GPU required but unavailable: {error}"),
    }
}

#[cfg(feature = "renderer-gpu")]
#[test]
#[ignore = "release GPU glass raster profile"]
fn gpu_glass_raster_profile() {
    profile_gpu_glass(0.0);
}

#[cfg(feature = "renderer-gpu")]
#[test]
#[ignore = "release GPU grain interior profile"]
fn gpu_glass_grain_profile() {
    profile_gpu_glass(0.18);
}

#[cfg(feature = "renderer-gpu")]
fn profile_gpu_glass(grain: f32) {
    assert!(!cfg!(debug_assertions));
    let mut context = gpu_context().expect("GPU profile requires a GPU");
    eprintln!("GPU glass renderer {}", context.renderer());
    let source = source();
    let image = source.prepared(1920, 1080, 6.0).unwrap();
    for (width, height, edge) in [
        (180, 40, 11.0),
        (360, 240, 30.0),
        (640, 480, 30.0),
        (960, 720, 30.0),
        (1280, 720, 30.0),
        (1920, 1080, 30.0),
    ] {
        let rect = Rect::from_wh(width as f32, height as f32);
        let radii = Corners::all(25.0_f32.min(height as f32 / 2.0));
        let filter = VisualFilter {
            refract: true,
            refract_depth: 40.0,
            refract_edge: edge,
            dispersion: 4.0,
            grain,
            ..VisualFilter::NONE
        };
        let mut target = context.offscreen_target(width, height).unwrap();
        let mut time = |split: bool, frames| {
            context.finish();
            let start = Instant::now();
            for _ in 0..frames {
                let shader = backdrop(&image, (0.0, 0.0));
                if split {
                    let canvas = target.canvas();
                    assert!(draw_lens(
                        canvas,
                        rect,
                        radii,
                        filter,
                        shader,
                        flat_lens_interior(canvas, rect, radii, filter)
                    ));
                } else {
                    let canvas = target.canvas();
                    draw_shader(
                        canvas,
                        rect,
                        radii,
                        lens_shader(canvas, rect, radii, filter, shader).unwrap(),
                    );
                }
                context.flush();
            }
            context.finish();
            start.elapsed()
        };
        time(false, 8);
        time(true, 8);
        for run in 0..5 {
            for split in [run % 2 == 0, run % 2 != 0] {
                let elapsed = time(split, 50);
                eprintln!(
                    "GPU glass {width}x{height} run={run} split={split} frames=50 total={elapsed:?}"
                );
            }
        }
    }
}

#[cfg(feature = "renderer-gpu")]
#[test]
fn gpu_glass_interior_matches_full_lens_at_fractional_origins() {
    let Some(mut context) = gpu_context() else {
        return;
    };
    let source = source();
    let filter = VisualFilter {
        refract: true,
        refract_depth: 12.0,
        refract_edge: 8.0,
        dispersion: 3.0,
        ..VisualFilter::NONE
    };
    let rect = Rect::from_xywh(4.0, 3.0, 118.0, 56.0);
    let radii = Corners::all(13.0);
    for (offset, grain) in [0.0, 0.25, 0.5, 0.75]
        .into_iter()
        .flat_map(|offset| [(offset, 0.0), (offset, 0.18)])
    {
        let filter = VisualFilter { grain, ..filter };
        let mut render = |reference| {
            let mut target = context.offscreen_target(128, 64).unwrap();
            let canvas = target.canvas();
            canvas.clear(skia_safe::Color::TRANSPARENT);
            canvas.translate((offset, offset));
            let shader = backdrop(&source.pixels.image().unwrap(), (2.5, 1.25));
            if reference {
                let lens = if grain == 0.0 {
                    reference_lens_shader(rect, radii, filter, shader)
                } else {
                    lens_shader(canvas, rect, radii, filter, shader)
                }
                .unwrap();
                draw_shader(canvas, rect, radii, lens);
            } else {
                assert!(draw_lens(
                    canvas,
                    rect,
                    radii,
                    filter,
                    shader,
                    flat_lens_interior(canvas, rect, radii, filter)
                ));
            }
            target.read_back(&mut context).unwrap()
        };
        let reference = render(true);
        let optimized = render(false);
        let worst = reference
            .data()
            .iter()
            .zip(optimized.data())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(
            worst <= 1,
            "offset {offset}, grain {grain}, worst channel delta {worst}"
        );
    }
}

fn timed_draws(
    image: &skia_safe::Image,
    size: (i32, i32),
    filter: VisualFilter,
    reference: bool,
    frames: usize,
) -> Duration {
    let mut surface = surfaces::raster_n32_premul(size).unwrap();
    let rect = Rect::from_wh(size.0 as f32, size.1 as f32);
    let radii = if filter.refract_edge > 0.0 {
        Corners::all(25.0_f32.min(size.1 as f32 / 2.0))
    } else {
        Corners::zero()
    };
    let start = Instant::now();
    for _ in 0..frames {
        let shader = backdrop(image, (0.0, 0.0));
        if reference {
            draw_shader(
                surface.canvas(),
                rect,
                radii,
                reference_lens_shader(rect, radii, filter, shader).unwrap(),
            );
        } else {
            assert!(draw_backdrop(surface.canvas(), rect, radii, filter, shader));
        }
        std::hint::black_box(&surface);
    }
    start.elapsed()
}

#[test]
#[ignore = "release-only glass raster profile and unrefracted wallpaper gate"]
fn glass_raster_profile() {
    assert!(!cfg!(debug_assertions), "run with --release");
    let source = source();
    let plain = VisualFilter {
        refract: true,
        ..VisualFilter::NONE
    };
    let glass = VisualFilter {
        refract: true,
        refract_depth: 40.0,
        refract_edge: 30.0,
        dispersion: 4.0,
        blur_radius: 6.0,
        grain: 0.0,
        ..VisualFilter::NONE
    };
    for size in [(1920, 1080), (3840, 2160)] {
        let started = Instant::now();
        let image = source.prepared(size.0, size.1, 0.0).unwrap();
        let cold = started.elapsed();
        let _ = timed_draws(&image, size, plain, true, 2);
        let _ = timed_draws(&image, size, plain, false, 2);
        for run in 0..3 {
            let (before, after) = if run % 2 == 0 {
                (
                    timed_draws(&image, size, plain, true, 10),
                    timed_draws(&image, size, plain, false, 10),
                )
            } else {
                let after = timed_draws(&image, size, plain, false, 10);
                (timed_draws(&image, size, plain, true, 10), after)
            };
            eprintln!(
                "wallpaper {size:?} run={run} cold_prepare={cold:?} frames=10 lens={before:?} direct={after:?} ratio={:.2}",
                before.as_secs_f64() / after.as_secs_f64()
            );
            assert!(
                after.as_secs_f64() * 1.2 < before.as_secs_f64(),
                "unrefracted_wallpaper_speedup must exceed 1.2x"
            );
        }
    }
    let started = Instant::now();
    let _ = source.prepared(1920, 1080, glass.blur_radius).unwrap();
    eprintln!("glass cold_prepare={:?}", started.elapsed());
    for size in [(180, 40), (360, 240), (1920, 1080)] {
        let glass = if size.1 == 40 {
            VisualFilter {
                refract_depth: 12.0,
                refract_edge: 11.0,
                dispersion: 1.5,
                blur_radius: 5.0,
                ..glass
            }
        } else {
            glass
        };
        let image = source.prepared(1920, 1080, glass.blur_radius).unwrap();
        let _ = timed_draws(&image, size, glass, true, 2);
        let _ = timed_draws(&image, size, glass, false, 2);
        for run in 0..3 {
            let (before, elapsed) = if run % 2 == 0 {
                (
                    timed_draws(&image, size, glass, true, 10),
                    timed_draws(&image, size, glass, false, 10),
                )
            } else {
                let elapsed = timed_draws(&image, size, glass, false, 10);
                (timed_draws(&image, size, glass, true, 10), elapsed)
            };
            eprintln!(
                "glass {size:?} run={run} frames=10 reference={before:?} total={elapsed:?} per_frame={:?}",
                elapsed / 10
            );
        }
    }
}

fn full_resolution_blur(source: &BackdropSource, size: (i32, i32), blur: f32) -> Vec<u8> {
    let mut surface = surfaces::raster_n32_premul(size).unwrap();
    let (iw, ih) = (source.pixels.dimensions.width as f32, source.pixels.dimensions.height as f32);
    let scale = (size.0 as f32 / iw).max(size.1 as f32 / ih);
    let (dw, dh) = (iw * scale, ih * scale);
    let mut paint = Paint::default();
    paint.set_image_filter(image_filters::blur(
        (blur / 2.0, blur / 2.0),
        TileMode::Clamp,
        None,
        None,
    ));
    surface.canvas().draw_image_rect_with_sampling_options(
        &source.pixels.image().unwrap(),
        None,
        Rect::from_xywh(
            (size.0 as f32 - dw) / 2.0,
            (size.1 as f32 - dh) / 2.0,
            dw,
            dh,
        ),
        SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear),
        &paint,
    );
    pixels(&mut surface)
}

fn banded_source() -> BackdropSource {
    test_bands(false)
}

fn test_bands(crossed: bool) -> BackdropSource {
    let mut surface = surfaces::raster_n32_premul((256, 160)).unwrap();
    for band in 0..32 {
        let mut paint = Paint::default();
        paint.set_color(if band % 2 == 0 {
            skia_safe::Color::from_argb(255, 250, 240, 20)
        } else {
            skia_safe::Color::from_argb(255, 10, 30, 200)
        });
        surface
            .canvas()
            .draw_rect(Rect::from_xywh(band as f32 * 8.0, 0.0, 8.0, 160.0), &paint);
    }
    if crossed {
        let mut paint = Paint::default();
        paint.set_color(skia_safe::Color::from_argb(192, 230, 15, 20));
        for row in 0..10 {
            surface
                .canvas()
                .draw_rect(Rect::from_xywh(0.0, row as f32 * 16.0, 256.0, 8.0), &paint);
        }
    }
    BackdropSource {
        path: PathBuf::new(),
        fingerprint: None,
        pixels: SourcePixels::resident(surface.image_snapshot()),
        prepared: Mutex::new(Vec::new()),
        samples_as_premul: OnceLock::new(),
    }
}

#[test]
fn downsampled_blur_matches_full_resolution_blur() {
    let source = banded_source();
    let size = (330, 190);
    for blur in [8.0, 20.0, 48.0] {
        let image = source.prepared(size.0, size.1, blur).unwrap();
        assert!(image.width() < size.0, "blur {blur} should downsample");
        let mut surface = surfaces::raster_n32_premul(size).unwrap();
        surface.canvas().clear(skia_safe::Color::TRANSPARENT);
        let frame = BackdropFrame {
            compositor_glass: false,
            origin: (0.0, 0.0),
            output: (size.0 as f32, size.1 as f32),
            source_beneath: true,
        };
        let mut local = Matrix::translate((-frame.origin.0, -frame.origin.1));
        local.pre_scale(
            (
                size.0 as f32 / image.width() as f32,
                size.1 as f32 / image.height() as f32,
            ),
            None,
        );
        let shader = image
            .to_shader(
                (TileMode::Clamp, TileMode::Clamp),
                SamplingOptions::new(FilterMode::Linear, MipmapMode::None),
                &local,
            )
            .unwrap();
        let filter = VisualFilter {
            refract: true,
            blur_radius: blur,
            ..VisualFilter::NONE
        };
        let rect = Rect::from_wh(size.0 as f32, size.1 as f32);
        assert!(draw_backdrop(
            surface.canvas(),
            rect,
            Corners::zero(),
            filter,
            shader
        ));
        let reference = full_resolution_blur(&source, size, blur);
        let actual = pixels(&mut surface);
        let max_error = reference
            .iter()
            .zip(&actual)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        let mean_error = reference
            .iter()
            .zip(&actual)
            .map(|(a, b)| a.abs_diff(*b) as f64)
            .sum::<f64>()
            / reference.len() as f64;
        // Hard 8px bands sit at the blur cutoff, the worst case for resampling;
        // Ganesh's own blur downsamples further than this.
        assert!(
            max_error <= 20,
            "blur {blur}: max channel error {max_error}"
        );
        assert!(
            mean_error <= 5.0,
            "blur {blur}: mean channel error {mean_error}"
        );
    }
}

#[test]
fn unblurred_and_light_blur_copies_keep_output_resolution() {
    let source = source();
    for blur in [0.0, 5.0, 7.5] {
        let image = source.prepared(160, 90, blur).unwrap();
        assert_eq!((image.width(), image.height()), (160, 90), "blur {blur}");
    }
}

#[test]
fn same_blur_cache_key_always_prepares_the_same_resolution() {
    for radii in [[7.99, 8.0], [8.0, 7.99]] {
        let source = source();
        for radius in radii {
            let image = source.prepared(160, 90, radius).unwrap();
            assert_eq!((image.width(), image.height()), (80, 45));
        }
    }
}

#[test]
fn oversized_prepared_image_is_returned_without_cache_admission_or_eviction() {
    let source = source();
    let budget = 16 * 16 * 4;
    let cached = source.prepared_with_budget(16, 16, 0.0, budget).unwrap();
    let oversized = source.prepared_with_budget(17, 16, 0.0, budget).unwrap();
    assert_eq!((oversized.width(), oversized.height()), (17, 16));
    let cache = source.prepared.lock().unwrap();
    assert_eq!(cache.len(), 1);
    assert_eq!(cache[0].1.unique_id(), cached.unique_id());
    drop(cache);
    let second = source.prepared_with_budget(17, 16, 0.0, budget).unwrap();
    assert_ne!(oversized.unique_id(), second.unique_id());
    assert_eq!(source.prepared.lock().unwrap().len(), 1);
    let replacement = source.prepared_with_budget(8, 16, 0.0, budget).unwrap();
    let cache = source.prepared.lock().unwrap();
    assert_eq!(cache.len(), 1);
    assert_eq!(cache[0].1.unique_id(), replacement.unique_id());
}

#[test]
fn edge_wallpaper_samples_match_the_full_lens_at_fractional_origins() {
    let source = test_bands(true);
    let size = (1153, 671);
    let rect = Rect::from_xywh(2.5, 1.25, 82.0, 52.0);
    for blur in [0.8, 1.6, 6.0] {
        let filter = VisualFilter {
            refract: true,
            refract_depth: 12.0,
            refract_edge: 10.0,
            refract_curve: VisualFilter::CIRCLE,
            reflection: 0.6,
            dispersion: 1.5,
            blur_radius: blur,
            ..VisualFilter::NONE
        };
        let full = PreparedKey::full(size.0, size.1, blur);
        let reference = test_bands(true)
            .prepare_area(full, PREPARED_CACHE_BYTES)
            .unwrap();
        for origin in [
            (425.5, 0.25),
            (445.0, 613.25),
            (-0.5, 302.25),
            (1065.25, 285.5),
        ] {
            let key = full.for_pane(rect, origin, filter);
            assert_ne!(key.area, full.area, "blur={blur}, origin={origin:?}");
            let strip = source.prepare_area(key, PREPARED_CACHE_BYTES).unwrap();
            let paint = |(area, image): &(SampleArea, skia_safe::Image)| {
                let mut surface = surfaces::raster_n32_premul((88, 56)).unwrap();
                let shader = image
                    .to_shader(
                        (TileMode::Clamp, TileMode::Clamp),
                        SamplingOptions::new(FilterMode::Linear, MipmapMode::None),
                        &area.local_matrix(origin, image),
                    )
                    .unwrap();
                assert!(draw_backdrop(
                    surface.canvas(),
                    rect,
                    Corners::all(16.0),
                    filter,
                    shader
                ));
                pixels(&mut surface)
            };
            let baseline = paint(&reference);
            let actual = paint(&strip);
            let error = baseline
                .iter()
                .zip(actual)
                .map(|(a, b)| a.abs_diff(b))
                .max()
                .unwrap();
            assert!(
                error <= 2,
                "blur={blur}, origin={origin:?}, key={key:?}, error={error}"
            );
        }
    }
}

#[test]
fn edge_wallpaper_adopts_a_larger_cached_area_and_skips_already_reduced_copies() {
    let source = source();
    let full = PreparedKey::full(1200, 800, 1.5);
    let rect = Rect::from_wh(240.0, 32.0);
    let strip = full.for_pane(rect, (120.0, 8.0), VisualFilter::NONE);
    assert_eq!(strip.area.h, 128);
    let (area, small) = source.prepare_area(strip, PREPARED_CACHE_BYTES).unwrap();
    assert_eq!(area, strip.area);
    let (_, large) = source.prepare_area(full, PREPARED_CACHE_BYTES).unwrap();
    let (area, hit) = source.prepare_area(strip, PREPARED_CACHE_BYTES).unwrap();
    assert_ne!(hit.unique_id(), small.unique_id());
    assert_eq!(area, full.area);
    assert_eq!(large.unique_id(), hit.unique_id());
    assert_eq!(source.prepared.lock().unwrap().len(), 1);
    for blur in [0.0, 8.0, 16.0] {
        let key = PreparedKey::full(1200, 800, blur);
        assert_eq!(key.for_pane(rect, (0.0, 0.0), VisualFilter::NONE), key);
    }
    assert_eq!(
        full.for_pane(rect, (320.0, 240.0), VisualFilter::NONE),
        full
    );
}

#[test]
#[ignore = "cold wallpaper cache memory comparison"]
fn edge_wallpaper_cache_profile() {
    for run in 0..5 {
        for strips in [run % 2 == 0, run % 2 != 0] {
            let source = banded_source();
            let start = Instant::now();
            let mut ids = Vec::new();
            for pass in 0..2 {
                for (n, blur) in [0.8, 1.0, 1.2, 1.6, 5.0].into_iter().enumerate() {
                    let mut key = PreparedKey::full(2880, 1800, blur);
                    if strips {
                        let filter = VisualFilter {
                            refract: true,
                            refract_depth: 12.0,
                            refract_edge: 10.0,
                            reflection: 0.6,
                            dispersion: 1.5,
                            blur_radius: blur,
                            ..VisualFilter::NONE
                        };
                        key = key.for_pane(
                            Rect::from_wh(288.0, 40.0),
                            (n as f32 * 319.0, if n < 3 { 12.0 } else { 1748.0 }),
                            filter,
                        );
                    }
                    let (_, image) = source.prepare_area(key, PREPARED_CACHE_BYTES).unwrap();
                    if pass == 0 {
                        ids.push(image.unique_id());
                    } else {
                        assert_eq!(image.unique_id(), ids[n]);
                    }
                }
            }
            let elapsed = start.elapsed();
            let cache = source.prepared.lock().unwrap();
            let bytes: i64 = cache
                .iter()
                .map(|(_, image)| i64::from(image.width()) * i64::from(image.height()) * 4)
                .sum();
            assert_eq!(cache.len(), 3);
            eprintln!(
                "edge_wallpaper_cache_profile run={run} strips={strips} bytes={bytes} elapsed={elapsed:?}"
            );
        }
    }
}

#[test]
fn prepared_cache_keeps_every_glass_theme_radius() {
    let source = source();
    let radii = [0.0, 5.0, 8.0, 12.0, 14.0, 16.0, 20.0, 22.0, 24.0];
    let first: Vec<_> = radii
        .iter()
        .map(|blur| source.prepared(2880, 1800, *blur).unwrap().unique_id())
        .collect();
    let second: Vec<_> = radii
        .iter()
        .map(|blur| source.prepared(2880, 1800, *blur).unwrap().unique_id())
        .collect();
    assert_eq!(first, second, "a theme's radii must not evict each other");
}

#[test]
#[ignore = "release-only cold backdrop preparation profile"]
fn backdrop_prepare_profile() {
    assert!(!cfg!(debug_assertions), "run with --release");
    let mut wallpaper = surfaces::raster_n32_premul((3840, 2160)).unwrap();
    for y in (0..2160).step_by(8) {
        let mut paint = Paint::default();
        paint.set_color(skia_safe::Color::from_argb(
            255,
            (y % 251) as u8,
            (y % 113) as u8,
            140,
        ));
        wallpaper
            .canvas()
            .draw_rect(Rect::from_xywh(0.0, y as f32, 3840.0, 8.0), &paint);
    }
    let image = wallpaper.image_snapshot();
    let image = image.with_default_mipmaps().unwrap_or(image);
    for run in 0..3 {
        let source = BackdropSource {
            path: PathBuf::new(),
            fingerprint: None,
            pixels: SourcePixels::resident(image.clone()),
            prepared: Mutex::new(Vec::new()),
            samples_as_premul: OnceLock::new(),
        };
        let mut total = Duration::ZERO;
        for blur in [0.0, 5.0, 8.0, 12.0, 14.0, 16.0, 20.0, 22.0, 24.0] {
            let started = Instant::now();
            let prepared = source.prepared(2880, 1800, blur).unwrap();
            let elapsed = started.elapsed();
            total += elapsed;
            eprintln!(
                "run={run} blur={blur} copy={}x{} cold_prepare={elapsed:?}",
                prepared.width(),
                prepared.height()
            );
        }
        eprintln!("run={run} all nine radii cold_prepare={total:?}");
    }
}

#[test]
fn rim_lights_only_the_glass_edge_over_what_is_beneath() {
    let gray = skia_safe::Color::from_argb(255, 60, 60, 60);
    let mut surface = surfaces::raster_n32_premul((96, 64)).unwrap();
    surface.canvas().clear(gray);
    let rect = Rect::from_xywh(8.0, 8.0, 80.0, 48.0);
    let radii = Corners {
        top_left: 12.0,
        top_right: 12.0,
        bottom_right: 12.0,
        bottom_left: 12.0,
    };
    let filter = VisualFilter {
        refract: true,
        refract_depth: 12.0,
        refract_edge: 20.0,
        ..VisualFilter::NONE
    };
    assert!(draw_rim(surface.canvas(), rect, radii, filter));
    let full = pixels(&mut surface);
    let red = |x: usize, y: usize| full[(y * 96 + x) * 4 + 2].max(full[(y * 96 + x) * 4]);
    assert_eq!(red(48, 32), 60, "the interior shows what is beneath");
    assert_eq!(red(2, 2), 60, "outside the glass is untouched");
    assert!(red(48, 8) > 60, "the top edge is lit");
    assert!(
        red(8, 32) > red(87, 32),
        "light comes from the top-left: left {} vs right {}",
        red(8, 32),
        red(87, 32)
    );

    // A partial repaint whose clip cuts the corner arc reproduces the full
    // paint's pixels.
    let mut clipped = surfaces::raster_n32_premul((96, 64)).unwrap();
    clipped.canvas().clear(gray);
    clipped
        .canvas()
        .clip_rect(Rect::from_xywh(13.0, 11.0, 40.0, 40.0), None, false);
    assert!(draw_rim(clipped.canvas(), rect, radii, filter));
    let clipped = pixels(&mut clipped);
    for y in 11..51 {
        for x in 13..53 {
            let index = (y * 96 + x) * 4;
            assert_eq!(
                &clipped[index..index + 4],
                &full[index..index + 4],
                "clipped rim pixel {x},{y}"
            );
        }
    }

    let flat = VisualFilter {
        refract: true,
        ..VisualFilter::NONE
    };
    assert!(!draw_rim(surface.canvas(), rect, radii, flat));
}

#[test]
fn rim_band_clip_matches_shading_the_whole_rect() {
    let corners = |top_left, top_right, bottom_right, bottom_left| Corners {
        top_left,
        top_right,
        bottom_right,
        bottom_left,
    };
    let cases = [
        (
            Rect::from_xywh(8.0, 8.0, 160.0, 96.0),
            corners(12.0, 12.0, 12.0, 12.0),
            20.0,
        ),
        (
            Rect::from_xywh(7.3, 9.6, 150.5, 90.2),
            corners(28.0, 4.0, 0.0, 16.0),
            25.0,
        ),
        (
            Rect::from_xywh(10.0, 10.0, 140.0, 80.0),
            corners(0.0, 0.0, 0.0, 0.0),
            8.0,
        ),
        (
            Rect::from_xywh(12.0, 6.0, 40.0, 100.0),
            corners(60.0, 60.0, 60.0, 60.0),
            30.0,
        ),
    ];
    for (rect, radii, edge) in cases {
        for grain in [0.0, 0.18] {
            let filter = VisualFilter {
                grain,
                refract: true,
                refract_depth: 12.0,
                refract_edge: edge,
                ..VisualFilter::NONE
            };
            let gray = skia_safe::Color::from_argb(170, 45, 80, 107);
            let mut banded = surfaces::raster_n32_premul((180, 116)).unwrap();
            banded.canvas().clear(gray);
            assert!(draw_rim(banded.canvas(), rect, radii, filter));
            let mut whole = surfaces::raster_n32_premul((180, 116)).unwrap();
            whole.canvas().clear(gray);
            let paint = rim_paint(
                whole.canvas(),
                rect,
                radii,
                rim_width_for_edge(filter.refract_edge),
                filter.grain,
                RimLight::of(filter),
            )
            .unwrap();
            whole
                .canvas()
                .draw_rect(rect.with_outset((1.0, 1.0)), &paint);
            let difference = pixels(&mut banded)
                .into_iter()
                .zip(pixels(&mut whole))
                .map(|(a, b)| a.abs_diff(b))
                .max()
                .unwrap();
            assert!(
                difference <= u8::from(grain > 0.0),
                "rect {rect:?} radii {radii:?} edge {edge} grain {grain}: difference {difference}"
            );
        }
    }
}

#[test]
fn grain_without_a_bezel_preserves_the_unlit_edge() {
    let filter = VisualFilter {
        grain: 0.18,
        ..VisualFilter::NONE
    };
    let render = |rect| {
        let mut target = surfaces::raster_n32_premul((32, 32)).unwrap();
        target
            .canvas()
            .clear(skia_safe::Color::from_rgb(64, 64, 64));
        assert!(draw_rim(target.canvas(), rect, Corners::zero(), filter));
        pixels(&mut target)
    };
    let inset = render(Rect::from_xywh(4.0, 4.0, 24.0, 24.0));
    let full = render(Rect::from_wh(32.0, 32.0));
    for y in 4..28 {
        for x in 4..28 {
            let start = (y * 32 + x) * 4;
            assert_eq!(
                inset[start..start + 4],
                full[start..start + 4],
                "at ({x}, {y})"
            );
        }
    }
}

#[test]
fn grain_textures_the_backdrop_and_repaints_consistently() {
    let rect = Rect::from_xywh(8.0, 8.0, 80.0, 48.0);
    let radii = Corners::zero();
    let filter = VisualFilter {
        grain: 0.2,
        ..VisualFilter::NONE
    };
    let gray = skia_safe::Color::from_argb(255, 128, 128, 128);
    let mut full = surfaces::raster_n32_premul((96, 64)).unwrap();
    full.canvas().clear(gray);
    assert!(draw_rim(full.canvas(), rect, radii, filter));
    let full = pixels(&mut full);
    let samples: Vec<u8> = (20..40).map(|x| full[(32 * 96 + x) * 4]).collect();
    assert!(samples.iter().any(|v| *v < 128));
    assert!(samples.iter().any(|v| *v > 128));
    assert_eq!(full[(2 * 96 + 2) * 4], 128);
    let mut clipped = surfaces::raster_n32_premul((96, 64)).unwrap();
    clipped.canvas().clear(gray);
    clipped
        .canvas()
        .clip_rect(Rect::from_xywh(20.0, 20.0, 30.0, 20.0), None, false);
    assert!(draw_rim(clipped.canvas(), rect, radii, filter));
    let clipped = pixels(&mut clipped);
    for y in 20..40 {
        for x in 20..50 {
            let i = (y * 96 + x) * 4;
            assert_eq!(&full[i..i + 4], &clipped[i..i + 4]);
        }
    }
    let mut source_surface = surfaces::raster_n32_premul((96, 64)).unwrap();
    source_surface.canvas().clear(gray);
    let image = source_surface.image_snapshot();
    assert!(draw_backdrop(
        source_surface.canvas(),
        rect,
        radii,
        filter,
        backdrop(&image, (0.0, 0.0))
    ));
    let sampled = pixels(&mut source_surface);
    assert_eq!(
        &sampled[(32 * 96 + 20) * 4..(32 * 96 + 40) * 4],
        &full[(32 * 96 + 20) * 4..(32 * 96 + 40) * 4]
    );
}

#[cfg(feature = "renderer-gpu")]
#[test]
fn glass_grain_matches_gpu_at_output_coordinates() {
    let Some(mut context) = gpu_context() else {
        return;
    };
    let (w, h) = (128, 96);
    let mut cpu = surfaces::raster_n32_premul((w, h)).unwrap();
    let mut gpu = context.offscreen_target(w as u32, h as u32).unwrap();
    for origin in [(0.0, 0.0), (3072.0, 1290.0), (-315.0, -512.0)] {
        let draw = |canvas: &Canvas| {
            canvas.clear(skia_safe::Color::from_argb(255, 128, 128, 128));
            let save = canvas.save();
            canvas.translate((-origin.0, -origin.1));
            assert!(draw_rim(
                canvas,
                Rect::from_xywh(origin.0, origin.1, w as f32, h as f32),
                Corners::zero(),
                VisualFilter {
                    grain: 0.25,
                    ..VisualFilter::NONE
                }
            ));
            canvas.restore_to_count(save);
        };
        draw(cpu.canvas());
        draw(gpu.canvas());
        let reference = pixels(&mut cpu);
        let actual = gpu.read_back(&mut context).unwrap();
        let delta: Vec<_> = reference
            .chunks_exact(4)
            .zip(actual.data().chunks_exact(4))
            .map(|(a, b)| a[0].abs_diff(b[0]))
            .collect();
        let worst = *delta.iter().max().unwrap();
        let mismatches = delta.iter().filter(|v| **v > 1).count();
        let mean = delta.iter().map(|n| u32::from(*n)).sum::<u32>() as f32 / delta.len() as f32;
        eprintln!(
            "{} glass grain at {origin:?}: {mismatches}/{} above one level, worst {worst}, mean {mean:.3}",
            context.renderer(),
            delta.len()
        );
        assert_eq!(mismatches, 0);
    }
}

#[cfg(feature = "renderer-gpu")]
#[test]
#[ignore = "release glass grain CPU/GPU timing"]
fn glass_grain_draw_cost() {
    let mut context = gpu_context().unwrap();
    let size = (360, 240);
    let rect = Rect::from_wh(size.0 as f32, size.1 as f32);
    let radii = Corners::all(14.0);
    let filter = VisualFilter {
        grain: 0.18,
        refract_edge: 20.0,
        ..VisualFilter::NONE
    };
    let mut cpu = surfaces::raster_n32_premul(size).unwrap();
    let mut gpu = context.offscreen_target(1920, 1080).unwrap();
    for i in 0..4 {
        let now = Instant::now();
        for _ in 0..5 {
            assert!(draw_rim(cpu.canvas(), rect, radii, filter));
        }
        let cpu_time = now.elapsed();
        let now = Instant::now();
        for _ in 0..50 {
            assert!(draw_rim(
                gpu.canvas(),
                Rect::from_wh(1920.0, 1080.0),
                radii,
                filter
            ));
        }
        context.finish();
        if i > 0 {
            eprintln!(
                "{} CPU 5x360x240 {cpu_time:?}, GPU 50x1920x1080 {:?}",
                context.renderer(),
                now.elapsed()
            );
        }
    }
}

#[test]
#[ignore = "release native-size wallpaper preparation cost"]
fn native_wallpaper_preparation_cost() {
    let (width, height) = (3840, 2160);
    let mut surface = surfaces::raster_n32_premul((width, height)).unwrap();
    surface.canvas().clear(skia_safe::Color::BLUE);
    let image = surface.image_snapshot().with_default_mipmaps().unwrap();
    let source = BackdropSource {
        path: PathBuf::new(),
        fingerprint: None,
        pixels: SourcePixels::resident(image),
        prepared: Mutex::new(Vec::new()),
        samples_as_premul: OnceLock::new(),
    };
    for _ in 0..5 {
        source.prepared.lock().unwrap().clear();
        let now = Instant::now();
        let image = source.prepared(width, height, 0.0).unwrap();
        let elapsed = now.elapsed();
        assert_eq!(image.dimensions(), (width, height).into());
        let bytes = source
            .prepared
            .lock()
            .unwrap()
            .iter()
            .map(|(_, i)| i.width() as usize * i.height() as usize * 4)
            .sum::<usize>();
        eprintln!("4K native lens preparation {elapsed:?}, {bytes} additional raster bytes");
    }
}

#[test]
fn native_wallpaper_lens_matches_the_premultiplied_output_raster() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wallpaper.png");
    #[cfg(feature = "renderer-gpu")]
    let mut gpu = gpu_context();
    for variant in ["rgb", "opaque_rgba", "translucent_rgba"] {
        let rgba = image::RgbaImage::from_fn(128, 64, |x, y| {
            let v = ((x * 49 + y * 31) % 256) as u8;
            let alpha = if variant == "translucent_rgba" {
                v
            } else {
                255
            };
            image::Rgba([255 - v, v, v.rotate_left(3), alpha])
        });
        if variant == "rgb" {
            image::DynamicImage::ImageRgba8(rgba)
                .into_rgb8()
                .save(&path)
                .unwrap();
        } else {
            rgba.save(&path).unwrap();
        }
        let image = decode(&std::fs::read(&path).unwrap(), image::ImageFormat::Png)
            .unwrap()
            .with_default_mipmaps()
            .unwrap();
        let source = BackdropSource {
            pixels: SourcePixels::resident(image),
            ..source()
        };
        let mut raster = surfaces::raster_n32_premul((128, 64)).unwrap();
        raster.canvas().draw_image_rect_with_sampling_options(
            &source.pixels.image().unwrap(),
            None,
            Rect::from_wh(128.0, 64.0),
            SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear),
            &Paint::default(),
        );
        let reference = raster.image_snapshot();
        let prepared = source.prepared(128, 64, 0.04).unwrap();
        assert_eq!(
            source.pixels.image().unwrap().unique_id() == prepared.unique_id(),
            variant != "translucent_rgba"
        );
        assert_eq!(
            source.prepared.lock().unwrap().len(),
            usize::from(variant == "translucent_rgba")
        );
        let draw = |canvas: &Canvas, image| {
            canvas.clear(skia_safe::Color::TRANSPARENT);
            assert!(draw_backdrop(
                canvas,
                Rect::from_xywh(2.5, 1.75, 120.0, 60.0),
                Corners::all(7.5),
                VisualFilter {
                    refract: true,
                    refract_depth: 12.0,
                    refract_edge: 8.0,
                    dispersion: 3.0,
                    grain: 0.15,
                    ..VisualFilter::NONE
                },
                backdrop(image, (3.25, -2.5))
            ));
        };
        let compare = |a: &[u8], b: &[u8]| {
            let delta = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
            assert!(delta <= 1, "{variant} channel difference {delta}");
        };
        draw(raster.canvas(), &reference);
        let expected = pixels(&mut raster);
        draw(raster.canvas(), &prepared);
        compare(&pixels(&mut raster), &expected);
        #[cfg(feature = "renderer-gpu")]
        if let Some(context) = gpu.as_mut() {
            let mut target = context.offscreen_target(128, 64).unwrap();
            draw(target.canvas(), &reference);
            let expected = target.read_back(context).unwrap();
            draw(target.canvas(), &prepared);
            compare(target.read_back(context).unwrap().data(), expected.data());
        }
    }
}

#[test]
fn refracted_bezel_matches_reference_on_sharp_color_boundaries() {
    let source = banded_source();
    #[cfg(feature = "renderer-gpu")]
    let mut gpu = gpu_context();
    for (width, height, radius, depth, edge) in [
        (7.0, 7.0, 4.0, 40.0, 24.0),
        (120.0, 63.0, 25.0, 40.0, 30.0),
        (119.0, 62.0, 0.0, 2.0, 8.0),
        (107.5, 47.5, 9.0, 48.0, 1.0),
    ] {
        let rect = Rect::from_xywh(3.0, 2.5, width, height);
        let radii = Corners::all(radius);
        let filter = VisualFilter {
            refract: true,
            refract_depth: depth,
            refract_edge: edge,
            dispersion: 4.0,
            ..VisualFilter::NONE
        };
        let draw = |canvas: &Canvas, reference| {
            canvas.clear(skia_safe::Color::TRANSPARENT);
            let shader = backdrop(&source.pixels.image().unwrap(), (14.25, 4.75));
            let lens = if reference {
                reference_lens_shader(rect, radii, filter, shader)
            } else {
                lens_shader(canvas, rect, radii, filter, shader)
            }
            .unwrap();
            draw_shader(canvas, rect, radii, lens);
        };
        let compare = |a: &[u8], b: &[u8]| {
            let worst = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
            assert!(
                worst <= 1,
                "{width}×{height}, depth {depth}, edge {edge}, max channel difference {worst}"
            );
        };
        let mut raster = surfaces::raster_n32_premul((128, 72)).unwrap();
        draw(raster.canvas(), true);
        let expected = pixels(&mut raster);
        draw(raster.canvas(), false);
        compare(&pixels(&mut raster), &expected);
        #[cfg(feature = "renderer-gpu")]
        if let Some(context) = gpu.as_mut() {
            let mut target = context.offscreen_target(128, 72).unwrap();
            draw(target.canvas(), true);
            let expected = target.read_back(context).unwrap();
            draw(target.canvas(), false);
            compare(target.read_back(context).unwrap().data(), expected.data());
        }
    }
}

#[test]
#[ignore = "release CPU glass rim cache workload"]
fn glass_rim_mask_cost() {
    let filter = VisualFilter {
        refract: true,
        refract_depth: 20.0,
        refract_edge: 20.0,
        ..VisualFilter::NONE
    };
    for (width, height, radius) in [
        (180, 40, 9.0),
        (180, 40, 9999.0),
        (360, 240, 14.0),
        (1920, 1080, 25.0),
    ] {
        let radii = Corners::all(radius);
        let mut target = surfaces::raster_n32_premul((width, height)).unwrap();
        let canvas = target.canvas();
        for sparse in [false, true] {
            let time = |cached, frames| {
                let started = Instant::now();
                for i in 0..frames {
                    let rect = Rect::from_wh((width - i % 3) as f32, height as f32);
                    let save = canvas.save();
                    if sparse {
                        canvas.clip_rect(Rect::from_xywh(2.0, 2.0, 16.0, 16.0), None, false);
                    }
                    if cached {
                        assert!(draw_rim(canvas, rect, radii, filter));
                    } else {
                        assert!(draw_uncached_rim(
                            canvas,
                            rect,
                            radii,
                            rim_width_for_edge(filter.refract_edge),
                            0.0,
                            RimLight::of(filter)
                        ));
                    }
                    canvas.restore_to_count(save);
                }
                started.elapsed()
            };
            time(false, 2);
            time(true, 2);
            for sample in 0..3 {
                for cached in [sample % 2 == 0, sample % 2 != 0] {
                    eprintln!(
                        "rim {width}x{height} radius={radius} sparse={sparse} cached={cached} frames=40 {:?}",
                        time(cached, 40)
                    );
                }
            }
        }
    }
}

#[test]
fn reusable_rim_matches_direct_shader_across_sizes_clips_and_colors() {
    let source = banded_source();
    let filter = VisualFilter {
        refract: true,
        refract_depth: 20.0,
        refract_edge: 23.0,
        ..VisualFilter::NONE
    };
    let radii = Corners {
        top_left: 9.5,
        top_right: 4.0,
        bottom_left: 16.25,
        bottom_right: 12.0,
    };
    for (width, height) in [
        (7.0, 7.0),
        (21.0, 15.0),
        (128.0, 19.0),
        (17.0, 96.0),
        (56.0, 49.0),
        (89.0, 60.0),
        (158.0, 97.0),
    ] {
        let rect = Rect::from_xywh(-6.0, 3.0, width, height);
        for clip in [
            Rect::from_wh(170.0, 110.0),
            Rect::from_xywh(4.0, 3.0, 111.0, 7.0),
        ] {
            let paint = |cached| {
                let mut target = surfaces::raster_n32_premul((170, 110)).unwrap();
                let canvas = target.canvas();
                canvas.clear(skia_safe::Color::from_argb(137, 23, 87, 169));
                let mut tint = Paint::default();
                tint.set_alpha_f(0.65);
                canvas.draw_image(&source.pixels.image().unwrap(), (0.0, 0.0), Some(&tint));
                canvas.clip_rect(clip, None, false);
                canvas.translate((6.0, -2.0));
                if cached {
                    let mut warm = surfaces::raster_n32_premul((170, 110)).unwrap();
                    draw_rim(warm.canvas(), rect, radii, filter);
                    assert!(rim_cache::draw(
                        canvas,
                        rect,
                        radii,
                        rim_width_for_edge(filter.refract_edge),
                        RimLight::of(filter)
                    ));
                } else {
                    assert!(draw_uncached_rim(
                        canvas,
                        rect,
                        radii,
                        rim_width_for_edge(filter.refract_edge),
                        0.0,
                        RimLight::of(filter)
                    ));
                }
                pixels(&mut target)
            };
            let actual = paint(true);
            let expected = paint(false);
            let worst = actual
                .iter()
                .zip(expected)
                .map(|(a, b)| a.abs_diff(b))
                .max()
                .unwrap();
            assert_eq!(worst, 0, "rim {rect:?}, clip {clip:?}");
        }
    }
}

#[test]
fn prepared_extent_rounds_up_at_the_output_limit() {
    for factor in [1, 2, 4, 8] {
        for extent in [0, 1, 72, 73, i32::MAX - 1, i32::MAX] {
            let copy = i64::from(prepared_extent(extent, factor));
            assert!(copy * i64::from(factor) >= i64::from(extent));
            assert!((copy - 1) * i64::from(factor) < i64::from(extent));
        }
    }
}

#[test]
fn transformed_glass_grain_stays_on_surface_pixels() {
    #[cfg(feature = "renderer-gpu")]
    let mut gpu = std::env::var_os("MESH_REQUIRE_GPU").map(|_| {
        let mut context = gpu_context().unwrap();
        let target = context.offscreen_target(64, 48).unwrap();
        (context, target)
    });
    let mut cpu = surfaces::raster_n32_premul((64, 48)).unwrap();
    let gray = skia_safe::Color::from_argb(255, 128, 128, 128);
    for mode in 0..3 {
        let draw = |canvas: &Canvas, transform| {
            canvas.clear(gray);
            let saved = canvas.save();
            if transform {
                canvas.translate((10.25, 4.5));
                canvas.rotate(24.0, None);
                canvas.scale((1.75, 2.5));
            }
            let rect = Rect::from_xywh(-128.0, -128.0, 384.0, 384.0);
            let filter = VisualFilter {
                grain: 0.25,
                refract: true,
                refract_edge: if mode == 1 { 0.0 } else { 10.0 },
                refract_depth: 20.0,
                ..VisualFilter::NONE
            };
            if mode == 0 {
                assert!(draw_rim(canvas, rect, Corners::all(8.0), filter));
            } else {
                assert!(draw_backdrop(
                    canvas,
                    rect,
                    Corners::all(8.0),
                    filter,
                    skia_safe::shaders::color(gray)
                ));
            }
            canvas.restore_to_count(saved);
        };
        draw(cpu.canvas(), false);
        let reference = pixels(&mut cpu);
        let compare = |actual: &[u8]| {
            let worst = actual
                .iter()
                .zip(&reference)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(
                worst <= 1,
                "mode={mode} largest grain channel change={worst}"
            );
        };
        draw(cpu.canvas(), true);
        compare(&pixels(&mut cpu));
        let mut recorder = skia_safe::PictureRecorder::new();
        draw(
            recorder.begin_recording(Rect::from_wh(64.0, 48.0), false),
            true,
        );
        let picture = recorder.finish_recording_as_picture(None).unwrap();
        cpu.canvas().draw_picture(&picture, None, None);
        compare(&pixels(&mut cpu));
        #[cfg(feature = "renderer-gpu")]
        if let Some((context, target)) = gpu.as_mut() {
            draw(target.canvas(), true);
            compare(target.read_back(context).unwrap().data());
        }
    }
}

#[test]
#[ignore = "release glass interior damage workload"]
fn glass_interior_damage_cost() {
    let source = source();
    let mut surface = surfaces::raster_n32_premul((512, 320)).unwrap();
    let rect = Rect::from_xywh(4.0, 4.0, 500.0, 310.0);
    let radii = Corners::all(20.0);
    let shader = backdrop(&source.pixels.image().unwrap(), (0.25, 0.75));
    for size in [8.0, 32.0] {
        let canvas = surface.canvas();
        let saved = canvas.save();
        canvas.clip_rect(Rect::from_xywh(120.0, 80.0, size, size), None, false);
        for rim_only in [false, true] {
            for grain in [0.0, 0.18] {
                let filter = VisualFilter {
                    refract_depth: 20.0,
                    refract_edge: 10.0,
                    dispersion: 4.0,
                    grain,
                    ..VisualFilter::NONE
                };
                let draw = || {
                    if rim_only {
                        assert!(draw_rim(canvas, rect, radii, filter));
                    } else {
                        assert!(draw_backdrop(canvas, rect, radii, filter, shader.clone()));
                    }
                };
                draw();
                for _ in 0..3 {
                    let start = Instant::now();
                    for _ in 0..500 {
                        draw();
                    }
                    eprintln!(
                        "interior {size}px rim={rim_only} grain={grain} 500 draws {:?}",
                        start.elapsed()
                    );
                }
            }
        }
        canvas.restore_to_count(saved);
    }
}

#[cfg(feature = "renderer-gpu")]
#[test]
#[ignore = "release sparse GPU glass timing"]
fn gpu_glass_interior_damage_cost() {
    let source = source();
    let mut context = gpu_context().unwrap();
    let mut target = context.offscreen_target(512, 320).unwrap();
    let rect = Rect::from_wh(500.0, 310.0);
    let radii = Corners::all(40.0);
    let shader = backdrop(&source.pixels.image().unwrap(), (0.25, 0.75));
    for rotated in [false, true] {
        let saved = target.canvas().save();
        target
            .canvas()
            .clip_irect(skia_safe::IRect::from_xywh(140, 80, 8, 8), None);
        if rotated {
            target.canvas().rotate(11.0, None);
        }
        let filter = VisualFilter {
            refract_depth: 20.0,
            refract_edge: 10.0,
            dispersion: 4.0,
            ..VisualFilter::NONE
        };
        for run in 0..6 {
            for full_lens in [run % 2 == 0, run % 2 != 0] {
                context.finish();
                let start = Instant::now();
                for _ in 0..500 {
                    let canvas = target.canvas();
                    if full_lens {
                        assert!(draw_lens(canvas, rect, radii, filter, shader.clone(), None));
                    } else {
                        assert!(draw_backdrop(canvas, rect, radii, filter, shader.clone()));
                    }
                    context.flush();
                }
                context.finish();
                eprintln!(
                    "{} 500 sparse glass frames rotated={rotated} full_lens={full_lens} run={run} {:?}",
                    context.renderer(),
                    start.elapsed()
                );
            }
        }
        target.canvas().restore_to_count(saved);
    }
}

#[test]
fn glass_damage_inside_flat_interior_matches_full_paint() {
    let source = source();
    let shader = backdrop(&source.pixels.image().unwrap(), (0.25, 0.75));
    let rect = Rect::from_xywh(3.0, 4.0, 118.0, 54.0);
    let clip = skia_safe::IRect::from_xywh(37, 24, 21, 12);
    #[cfg(feature = "renderer-gpu")]
    let mut gpu = std::env::var_os("MESH_REQUIRE_GPU").map(|_| {
        let mut context = gpu_context().unwrap();
        let target = context.offscreen_target(128, 64).unwrap();
        (context, target)
    });
    let assert_region = |full: &[u8], partial: &[u8], backend, grain, rim, rotated| {
        for y in clip.top..clip.bottom {
            let start = (y as usize * 128 + clip.left as usize) * 4;
            let end = start + clip.width() as usize * 4;
            let worst = full[start..end]
                .iter()
                .zip(&partial[start..end])
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert_eq!(
                worst, 0,
                "{backend} grain={grain} rim={rim} rotated={rotated} y={y}"
            );
        }
    };
    for rim in [false, true] {
        for (grain, rotated) in [(0.0, false), (0.18, false), (0.0, true), (0.18, true)] {
            let filter = VisualFilter {
                grain,
                refract_depth: 20.0,
                refract_edge: 10.0,
                dispersion: 4.0,
                ..VisualFilter::NONE
            };
            let draw = |canvas: &Canvas, partial| {
                canvas.clear(skia_safe::Color::from_argb(137, 83, 46, 175));
                let saved = canvas.save();
                if partial {
                    canvas.clip_irect(clip, None);
                }
                if rotated {
                    canvas.rotate(7.5, Some((58.75, 29.5).into()));
                    canvas.scale((1.05, 0.95));
                }
                if rim {
                    assert!(draw_rim(canvas, rect, Corners::all(13.0), filter));
                } else {
                    assert!(draw_backdrop(
                        canvas,
                        rect,
                        Corners::all(13.0),
                        filter,
                        shader.clone()
                    ));
                }
                canvas.restore_to_count(saved);
            };
            let mut cpu = surfaces::raster_n32_premul((128, 64)).unwrap();
            draw(cpu.canvas(), false);
            let full = pixels(&mut cpu);
            draw(cpu.canvas(), true);
            assert_region(&full, &pixels(&mut cpu), "CPU", grain, rim, rotated);
            #[cfg(feature = "renderer-gpu")]
            if let Some((context, target)) = gpu.as_mut() {
                draw(target.canvas(), false);
                let full = target.read_back(context).unwrap();
                draw(target.canvas(), true);
                assert_region(
                    full.data(),
                    target.read_back(context).unwrap().data(),
                    "GPU",
                    grain,
                    rim,
                    rotated,
                );
            }
        }
    }
}

#[test]
fn scooped_rim_follows_all_four_corners_past_the_centerline() {
    let rect = Rect::from_wh(94.0, 52.0);
    let filter = VisualFilter {
        refract_edge: 32.0,
        ..VisualFilter::NONE
    };
    let background = skia_safe::Color::from_argb(255, 36, 36, 36);
    for corner in 0..4 {
        let mut radii = Corners::all(5.0);
        match corner {
            0 => radii.top_left = -42.0,
            1 => radii.top_right = -42.0,
            2 => radii.bottom_right = -42.0,
            _ => radii.bottom_left = -42.0,
        }
        // On the arc's specular line, past the centerline: the pixel centre
        // lies 41.7 px from the cutout's centre, 0.3 px inside the outline.
        let x = if matches!(corner, 1 | 2) { 64 } else { 29 };
        let y = if corner >= 2 { 22 } else { 29 };
        let clip = skia_safe::IRect::from_xywh(x - 3, y - 3, 10, 10);
        let render = |partial| {
            let mut surface = surfaces::raster_n32_premul((94, 52)).unwrap();
            let canvas = surface.canvas();
            canvas.clear(background);
            if partial {
                canvas.clip_irect(clip, None);
            }
            assert!(draw_rim(canvas, rect, radii, filter));
            pixels(&mut surface)
        };
        let full = render(false);
        let partial = render(true);
        assert!(full[((y * 94 + x) * 4) as usize] > 45, "corner={corner}");
        for row in clip.top..clip.bottom {
            let i = ((row * 94 + clip.left) * 4) as usize;
            let end = i + clip.width() as usize * 4;
            assert_eq!(&partial[i..end], &full[i..end], "corner={corner}");
        }
    }
}

#[test]
fn asymmetric_round_glass_follows_the_normalized_corner() {
    let source = banded_source();
    let rect = Rect::from_wh(94.0, 52.0);
    let filter = VisualFilter {
        refract_depth: 24.0,
        refract_edge: 20.0,
        dispersion: 2.0,
        ..VisualFilter::NONE
    };
    #[cfg(feature = "renderer-gpu")]
    let mut gpu = std::env::var_os("MESH_REQUIRE_GPU").map(|_| {
        let mut context = gpu_context().unwrap();
        let target = context.offscreen_target(94, 52).unwrap();
        (context, target)
    });
    let ground = skia_safe::Color::from_argb(255, 36, 36, 36);
    // 84 + 20 on the left side scales by 1/2 to fit the 52px height.
    let requested = Corners {
        top_left: 84.0,
        bottom_left: 20.0,
        bottom_right: 8.0,
        top_right: 2.0,
    };
    let mixed = Corners {
        top_left: 42.0,
        bottom_left: 10.0,
        bottom_right: -4.0,
        top_right: 1.0,
    };
    for rim in [false, true] {
        let draw = |canvas: &Canvas, radii| {
            canvas.clear(ground);
            if rim {
                assert!(draw_rim(canvas, rect, radii, filter));
            } else if radii == mixed {
                // Both images use the same rrect coverage so the comparison isolates the bezel.
                let lens = lens_shader(
                    canvas,
                    rect,
                    mixed,
                    filter,
                    backdrop(&source.pixels.image().unwrap(), (3.25, 2.0)),
                )
                .unwrap();
                draw_shader(canvas, rect, requested, lens);
            } else {
                assert!(draw_backdrop(
                    canvas,
                    rect,
                    radii,
                    filter,
                    backdrop(&source.pixels.image().unwrap(), (3.25, 2.0))
                ));
            }
        };
        let compare = |actual: &[u8], reference: &[u8]| {
            for y in 4..23 {
                let start = (y * 94 + 8) * 4;
                let end = start + 24 * 4;
                let worst = actual[start..end]
                    .iter()
                    .zip(&reference[start..end])
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap();
                assert!(worst <= 1, "rim={rim} row={y} max channel delta={worst}");
            }
            if rim {
                assert!(actual[(8 * 94 + 17) * 4] > 65);
            }
        };
        let mut cpu = surfaces::raster_n32_premul((94, 52)).unwrap();
        draw(cpu.canvas(), requested);
        let actual = pixels(&mut cpu);
        draw(cpu.canvas(), mixed);
        compare(&actual, &pixels(&mut cpu));
        #[cfg(feature = "renderer-gpu")]
        if let Some((context, target)) = gpu.as_mut() {
            draw(target.canvas(), requested);
            let actual = target.read_back(context).unwrap();
            draw(target.canvas(), mixed);
            compare(actual.data(), target.read_back(context).unwrap().data());
        }
    }
}

#[test]
fn live_lens_bends_prior_surface_pixels_and_preserves_center_alpha() {
    let rect = Rect::from_xywh(16.0, 8.0, 88.0, 48.0);
    let filter = VisualFilter {
        refract: true,
        refract_depth: 40.0,
        refract_edge: 18.0,
        dispersion: 4.0,
        ..VisualFilter::NONE
    };
    let draw = |canvas: &Canvas, bend| {
        canvas.clear(skia_safe::Color::from_argb(128, 255, 0, 0));
        let mut paint = Paint::default();
        paint.set_color(skia_safe::Color::from_argb(192, 0, 0, 255));
        paint.set_blend_mode(skia_safe::BlendMode::Src);
        canvas.draw_rect(Rect::from_xywh(29.0, 0.0, 100.0, 64.0), &paint);
        if bend {
            let lens = live_lens_filter(rect, Corners::all(7.0), filter, None).unwrap();
            let saved = canvas.save();
            canvas.clip_rect(rect, None, false);
            paint.set_alpha(255);
            let layer = canvas.save_layer(
                &skia_safe::canvas::SaveLayerRec::default()
                    .paint(&paint)
                    .backdrop(&lens)
                    .backdrop_tile_mode(TileMode::Clamp),
            );
            canvas.restore_to_count(layer);
            canvas.restore_to_count(saved);
        }
    };
    let check = |before: &[u8], after: &[u8]| {
        let pixel = |data: &[u8], x: usize| {
            <[u8; 4]>::try_from(&data[(32 * 128 + x) * 4..(32 * 128 + x + 1) * 4]).unwrap()
        };
        assert_eq!(pixel(before, 12), pixel(after, 12));
        assert_eq!(pixel(before, 60), pixel(after, 60));
        let displaced: Vec<_> = (16..29).filter(|x| pixel(after, *x)[3] == 192).collect();
        assert!(
            !displaced.is_empty(),
            "edge alpha: {:?}",
            (16..29).map(|x| pixel(after, x)).collect::<Vec<_>>()
        );
    };
    let mut surface = surfaces::raster_n32_premul((128, 64)).unwrap();
    draw(surface.canvas(), false);
    let before = pixels(&mut surface);
    draw(surface.canvas(), true);
    check(&before, &pixels(&mut surface));
    #[cfg(feature = "renderer-gpu")]
    if let Some(mut context) = gpu_context() {
        let mut target = context.offscreen_target(128, 64).unwrap();
        draw(target.canvas(), false);
        let before = target.read_back(&mut context).unwrap();
        draw(target.canvas(), true);
        check(
            before.data(),
            target.read_back(&mut context).unwrap().data(),
        );
    }
}

#[test]
fn live_glass_flat_center_keeps_single_pixel_detail_at_large_depth() {
    let rect = Rect::from_wh(128.0, 64.0);
    let mut surface = surfaces::raster_n32_premul((128, 64)).unwrap();
    let render = |canvas: &Canvas, depth| {
        canvas.clear(skia_safe::Color::BLUE);
        let mut paint = Paint::default();
        paint.set_color(skia_safe::Color::RED);
        for x in (0..128).step_by(2) {
            canvas.draw_rect(Rect::from_xywh(x as f32, 0.0, 1.0, 64.0), &paint);
        }
        let filter = VisualFilter {
            refract: true,
            refract_depth: depth,
            refract_edge: 8.0,
            dispersion: 4.0,
            ..VisualFilter::NONE
        };
        let lens = live_lens_filter(rect, Corners::zero(), filter, None).unwrap();
        paint.set_blend_mode(skia_safe::BlendMode::Src);
        let save = canvas.save_layer(
            &skia_safe::canvas::SaveLayerRec::default()
                .paint(&paint)
                .backdrop(&lens),
        );
        canvas.restore_to_count(save);
    };
    let check = |pixels: &[u8], depth| {
        for x in 44..84 {
            let v = &pixels[(32 * 128 + x) * 4..(32 * 128 + x + 1) * 4];
            let expected = if x % 2 == 0 {
                [0, 0, 255, 255]
            } else {
                [255, 0, 0, 255]
            };
            assert_eq!(v, expected, "x={x} depth={depth}");
        }
    };
    #[cfg(feature = "renderer-gpu")]
    let mut gpu = gpu_context().map(|mut ctx| {
        let target = ctx.offscreen_target(128, 64).unwrap();
        (ctx, target)
    });
    for depth in [40., 128., 256., 512.] {
        render(surface.canvas(), depth);
        check(&pixels(&mut surface), depth);
        #[cfg(feature = "renderer-gpu")]
        if let Some((ctx, target)) = gpu.as_mut() {
            render(target.canvas(), depth);
            check(target.read_back(ctx).unwrap().data(), depth);
        }
    }
}

#[test]
fn live_raster_sampler_matches_native_displacement_and_translucent_clamp() {
    let source = source();
    for (depth, detail) in [(8.0, false), (28.0, false), (24.0, true)] {
        for sigma in [0.0, 3.0] {
            let rect = Rect::from_xywh(0.0, 0.0, 76.0, 43.0);
            let optics = VisualFilter {
                refract: true,
                refract_depth: depth,
                refract_edge: 12.0,
                dispersion: 7.0,
                ..VisualFilter::NONE
            };
            let blur = if sigma > 0.0 {
                image_filters::blur((sigma, sigma), TileMode::Clamp, None, None)
            } else {
                None
            };
            let graph = live_lens_filter(rect, Corners::all(7.0), optics, blur.clone()).unwrap();
            let render = |direct| {
                let mut surface = surfaces::raster_n32_premul((128, 64)).unwrap();
                let canvas = surface.canvas();
                canvas.clear(skia_safe::Color::TRANSPARENT);
                canvas.draw_image(&source.pixels.image().unwrap(), (0, 0), None);
                if detail {
                    for x in 0..128 {
                        let mut p = Paint::default();
                        let c = (x * 93) as u8;
                        p.set_color(skia_safe::Color::from_argb(96 | c, c, c.rotate_left(2), !c));
                        p.set_blend_mode(skia_safe::BlendMode::Src);
                        canvas.draw_rect(Rect::from_xywh(x as f32, 0.0, 1.0, 64.0), &p);
                    }
                }
                let mut paint = Paint::default();
                paint.set_blend_mode(skia_safe::BlendMode::Src);
                let saved = canvas.save();
                canvas.clip_rect(rect, None, false);
                if direct {
                    let lens = raster_lens(
                        canvas,
                        rect,
                        Corners::all(7.0),
                        optics,
                        &graph,
                        blur.as_ref(),
                    )
                    .expect("direct CPU lens");
                    lens.draw(canvas, &mut paint);
                } else {
                    let layer = canvas.save_layer(
                        &skia_safe::canvas::SaveLayerRec::default()
                            .paint(&paint)
                            .backdrop(&graph)
                            .backdrop_tile_mode(TileMode::Clamp),
                    );
                    canvas.restore_to_count(layer);
                }
                canvas.restore_to_count(saved);
                pixels(&mut surface)
            };
            let reference = render(false);
            let actual = render(true);
            let (index, worst) = actual
                .iter()
                .zip(&reference)
                .map(|(a, b)| a.abs_diff(*b))
                .enumerate()
                .max_by_key(|(_, delta)| *delta)
                .unwrap();
            assert!(
                worst <= 2,
                "depth={depth} sigma={sigma} at ({},{}) a={} b={} worst={worst}",
                index / 4 % 128,
                index / 4 / 128,
                actual[index],
                reference[index]
            );
        }
    }
}

struct LiquidDraw {
    rect: Rect,
    radii: Corners,
    filter: VisualFilter,
    clip: Option<Rect>,
}

/// The shipped Liquid Glass panes over a 2880x1800 wallpaper: the dock shelf
/// (whole shelf, then one hover frame's tile damage with its lens) and the
/// floating bar.
fn liquid_workloads() -> Vec<(&'static str, (i32, i32), (f32, f32), Vec<LiquidDraw>)> {
    let liquid = |blur, depth, edge, dispersion| VisualFilter {
        refract: true,
        blur_radius: blur,
        refract_depth: depth,
        refract_edge: edge,
        refract_curve: VisualFilter::CIRCLE,
        dispersion,
        reflection: 0.7,
        ..VisualFilter::NONE
    };
    let dock = liquid(1.0, 22.0, 22.0, 2.5);
    let shelf = Rect::from_xywh(1010.0, 24.0, 860.0, 90.0);
    let shoulders = Corners {
        top_left: 24.0,
        top_right: 24.0,
        bottom_right: 0.0,
        bottom_left: 0.0,
    };
    let tile_damage = Rect::from_xywh(1100.0, 14.0, 100.0, 100.0);
    vec![
        (
            "dock",
            (2880, 114),
            (0.0, 1686.0),
            vec![LiquidDraw {
                rect: shelf,
                radii: shoulders,
                filter: dock,
                clip: None,
            }],
        ),
        (
            "dock-hover",
            (2880, 114),
            (0.0, 1686.0),
            vec![
                LiquidDraw {
                    rect: shelf,
                    radii: shoulders,
                    filter: dock,
                    clip: Some(tile_damage),
                },
                LiquidDraw {
                    rect: Rect::from_xywh(1118.0, 34.0, 64.0, 64.0),
                    radii: Corners::all(18.0),
                    filter: liquid(0.0, 14.0, 12.0, 2.0),
                    clip: Some(tile_damage),
                },
            ],
        ),
        (
            "bar",
            (2856, 48),
            (12.0, 12.0),
            vec![LiquidDraw {
                rect: Rect::from_xywh(0.0, 1.0, 2856.0, 46.0),
                radii: Corners::all(16.0),
                filter: liquid(0.8, 10.0, 10.0, 2.0),
                clip: None,
            }],
        ),
    ]
}

const LIQUID_OUTPUT: (f32, f32) = (2880.0, 1800.0);

/// The pane as `draw_refraction` drew it before lens tiles: the toned
/// wallpaper shader, evaluated for every damaged pixel.
fn draw_direct_refraction(canvas: &Canvas, origin: (f32, f32), draw: &LiquidDraw) {
    let source = SOURCE.lock().unwrap().clone().unwrap();
    let prepared = source
        .prepared(
            LIQUID_OUTPUT.0 as i32,
            LIQUID_OUTPUT.1 as i32,
            draw.filter.blur_radius,
        )
        .unwrap();
    let mut local = Matrix::translate((-origin.0, -origin.1));
    local.pre_scale(
        (
            LIQUID_OUTPUT.0 / prepared.width() as f32,
            LIQUID_OUTPUT.1 / prepared.height() as f32,
        ),
        None,
    );
    let shader = prepared
        .to_shader(
            (TileMode::Clamp, TileMode::Clamp),
            SamplingOptions::new(FilterMode::Linear, MipmapMode::None),
            &local,
        )
        .unwrap()
        .with_color_filter(glass_tone(draw.filter));
    assert!(draw_backdrop(canvas, draw.rect, draw.radii, draw.filter, shader));
}

fn paint_liquid(canvas: &Canvas, origin: (f32, f32), draws: &[LiquidDraw], direct: bool) {
    let frame = BackdropFrame {
        compositor_glass: false,
        origin,
        output: LIQUID_OUTPUT,
        source_beneath: true,
    };
    for draw in draws {
        let saved = canvas.save();
        if let Some(clip) = draw.clip {
            canvas.clip_rect(clip, None, false);
        }
        if direct {
            draw_direct_refraction(canvas, origin, draw);
        } else {
            assert!(draw_refraction(
                canvas,
                draw.rect,
                draw.radii,
                draw.filter,
                frame,
                mesh_core_elements::AffineTransform::IDENTITY
            ));
        }
        assert!(draw_rim(canvas, draw.rect, draw.radii, draw.filter));
        canvas.restore_to_count(saved);
    }
}

#[test]
#[ignore = "release Liquid Glass dock and bar material cost"]
fn liquid_glass_material_cost() {
    assert!(!cfg!(debug_assertions), "run with --release");
    let _guard = crate::resource_state_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let path = std::env::var_os("MESH_BENCH_WALLPAPER")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let path = dir.path().join("wallpaper.png");
            image::RgbaImage::from_fn(2880, 1800, |x, y| {
                image::Rgba([
                    ((x / 5 + y / 17) % 256) as u8,
                    ((x / 19 + y / 3) % 256) as u8,
                    ((x / 7 + y / 11) % 256) as u8,
                    255,
                ])
            })
            .save(&path)
            .unwrap();
            path
        });
    set_backdrop_image(Some(&path)).unwrap();
    let runs = 5;
    for (name, size, origin, draws) in liquid_workloads() {
        let mut surface = surfaces::raster_n32_premul(size).unwrap();
        let frames = 20;
        let mut samples = [Vec::new(), Vec::new()];
        // The first run warms the prepared wallpaper, rim and lens caches.
        for run in 0..=runs {
            for direct in [run % 2 == 0, run % 2 != 0] {
                let start = Instant::now();
                for _ in 0..frames {
                    paint_liquid(surface.canvas(), origin, &draws, direct);
                    std::hint::black_box(surface.canvas().local_clip_bounds());
                }
                if run > 0 {
                    samples[usize::from(direct)]
                        .push(start.elapsed().as_secs_f64() * 1000.0 / frames as f64);
                }
            }
        }
        for (samples, path) in samples.iter_mut().zip(["cached", "direct"]) {
            samples.sort_by(f64::total_cmp);
            eprintln!(
                "liquid CPU {name} {}x{} {path} per-frame ms min={:.3} median={:.3} max={:.3}",
                size.0,
                size.1,
                samples[0],
                samples[samples.len() / 2],
                samples[samples.len() - 1]
            );
        }
    }
    #[cfg(feature = "renderer-gpu")]
    if let Some(mut context) = gpu_context() {
        for (name, size, origin, draws) in liquid_workloads() {
            let mut target = context.offscreen_target(size.0 as u32, size.1 as u32).unwrap();
            let frames = 200;
            let mut samples = Vec::new();
            for run in 0..=runs {
                context.finish();
                let start = Instant::now();
                for _ in 0..frames {
                    paint_liquid(target.canvas(), origin, &draws, false);
                    context.flush();
                }
                context.finish();
                if run > 0 {
                    samples.push(start.elapsed().as_secs_f64() * 1000.0 / frames as f64);
                }
            }
            samples.sort_by(f64::total_cmp);
            eprintln!(
                "liquid GPU {} {name} {}x{} per-frame ms min={:.3} median={:.3} max={:.3}",
                context.renderer(),
                size.0,
                size.1,
                samples[0],
                samples[samples.len() / 2],
                samples[samples.len() - 1]
            );
        }
    }
    set_backdrop_image(None).unwrap();
}

#[test]
fn cached_lens_pane_matches_drawing_it_directly() {
    let _guard = crate::resource_state_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wallpaper.png");
    // Light and dark stripes put lens samples on both sides of the tone's knee.
    image::RgbaImage::from_fn(192, 108, |x, y| {
        let v = ((x * 3 + y * 5) % 96) as u8;
        if (x / 6 + y / 9) % 2 == 0 {
            image::Rgba([160 + v, 200 + v / 2, 230, 255])
        } else {
            image::Rgba([20 + v / 2, 40 + v, 30, 255])
        }
    })
    .save(&path)
    .unwrap();
    set_backdrop_image(Some(&path)).unwrap();
    let frame = BackdropFrame {
        compositor_glass: false,
        origin: (20.0, 30.0),
        output: (192.0, 108.0),
        source_beneath: true,
    };
    let liquid = VisualFilter {
        refract: true,
        blur_radius: 1.0,
        refract_depth: 14.0,
        refract_edge: 12.0,
        refract_curve: VisualFilter::CIRCLE,
        dispersion: 2.5,
        reflection: 0.7,
        ..VisualFilter::NONE
    };
    let squircle = VisualFilter {
        blur_radius: 6.0,
        refract_curve: VisualFilter::SQUIRCLE,
        reflection: 0.0,
        ..liquid
    };
    let rect = Rect::from_xywh(4.5, 4.0, 118.0, 55.5);
    let shoulders = Corners {
        top_left: 18.0,
        top_right: 18.0,
        bottom_right: 0.0,
        bottom_left: 0.0,
    };
    let scooped = Corners {
        top_left: -12.0,
        ..shoulders
    };
    for (filter, radii) in [
        (liquid, Corners::all(18.0)),
        (squircle, shoulders),
        (liquid, scooped),
    ] {
        for translate in [(0.0, 0.0), (0.25, 0.5), (3.0, -2.0)] {
            for clip in [None, Some(Rect::from_xywh(40.0, 0.0, 30.0, 64.0))] {
                let paint = || {
                    let mut surface = surfaces::raster_n32_premul((128, 64)).unwrap();
                    let canvas = surface.canvas();
                    // A translucent destination checks the edge blend too.
                    canvas.clear(skia_safe::Color::from_argb(96, 200, 40, 90));
                    canvas.translate(translate);
                    if let Some(clip) = clip {
                        canvas.clip_rect(clip, None, false);
                    }
                    assert!(draw_refraction(
                        canvas,
                        rect,
                        radii,
                        filter,
                        frame,
                        mesh_core_elements::AffineTransform::IDENTITY
                    ));
                    pixels(&mut surface)
                };
                lens_cache::clear();
                let direct = paint();
                assert_eq!(lens_cache::cached_bytes(), 0, "first paint draws directly");
                let rasterized = paint();
                assert!(lens_cache::cached_bytes() > 0, "second paint rasterizes");
                let cached = paint();
                assert_eq!(rasterized, cached);
                assert!(
                    direct == cached,
                    "{radii:?}, translate {translate:?}, clip {clip:?}"
                );
            }
        }
    }
    set_backdrop_image(None).unwrap();
}

#[test]
fn small_blur_radii_share_a_prepared_copy() {
    assert_eq!(prepared_blur_tenths(0.0), 0);
    assert_eq!(prepared_blur_tenths(0.8), 10);
    assert_eq!(prepared_blur_tenths(1.0), 10);
    assert_eq!(prepared_blur_tenths(1.2), 10);
    assert_eq!(prepared_blur_tenths(1.6), 15);
    assert_eq!(prepared_blur_tenths(22.0), 220);
}

#[test]
fn released_source_pixels_decode_again_to_the_same_copies() {
    let png = source()
        .pixels
        .image()
        .unwrap()
        .encode(None, skia_safe::EncodedImageFormat::PNG, None)
        .unwrap();
    let source = BackdropSource {
        path: PathBuf::new(),
        fingerprint: None,
        pixels: SourcePixels::decode(Arc::from(png.as_bytes()), image::ImageFormat::Png).unwrap(),
        prepared: Mutex::new(Vec::new()),
        samples_as_premul: OnceLock::new(),
    };
    let pixels = |image: skia_safe::Image| {
        let info = image.image_info().with_dimensions(image.dimensions());
        let mut bytes = vec![0u8; info.compute_min_byte_size()];
        assert!(image.read_pixels(&info, &mut bytes, info.min_row_bytes(), (0, 0), skia_safe::image::CachingHint::Allow));
        bytes
    };
    let before = pixels(source.prepared(100, 50, 2.0).unwrap());
    assert!(source.pixels.release());
    assert!(source.pixels.decoded.lock().unwrap().is_none());
    source.prepared.lock().unwrap().clear();
    let after = pixels(source.prepared(100, 50, 2.0).unwrap());
    assert_eq!(before, after);

    assert!(source.pixels.image_for_direct_draw().is_some());
    assert!(!source.pixels.release(), "pixels drawn directly stay decoded");
}

#[test]
#[ignore = "release wallpaper preparation profile"]
fn blurred_wallpaper_preparation_cost() {
    let mut surface = surfaces::raster_n32_premul((2880, 1800)).unwrap();
    surface.canvas().clear(skia_safe::Color::BLUE);
    let mut source = source();
    source.pixels = SourcePixels::resident(surface.image_snapshot());
    drop(surface);
    for (width, height) in [(2880, 1800), (3200, 2000), (1920, 1200)] {
        for _ in 0..4 {
            source.prepared.lock().unwrap().clear();
            let start = Instant::now();
            for blur in [1.0, 1.5] {
                let image = source.prepared(width, height, blur).unwrap();
                assert_eq!(image.dimensions(), (width, height).into());
            }
            eprintln!(
                "wallpaper {width} {height} {:.3}",
                start.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
}

#[test]
fn blurred_wallpaper_matches_mipmapped_cover_fit() {
    let mut reference = source();
    let source = source();
    let image = source
        .pixels
        .image()
        .unwrap()
        .with_default_mipmaps()
        .unwrap();
    reference.pixels = SourcePixels::resident(image);
    for (width, height, radius) in [(128, 64, 1.0), (179, 81, 1.5), (79, 83, 1.0), (83, 41, 1.5)] {
        let image = source.prepared(width, height, radius).unwrap();
        let size = (width, height);
        let mut actual = surfaces::raster_n32_premul(size).unwrap();
        actual.canvas().draw_image(&image, (0, 0), None);
        assert!(
            pixels(&mut actual) == full_resolution_blur(&reference, size, radius),
            "{width}×{height}, blur {radius}"
        );
    }
}
