use super::*;

pub(super) fn draw(canvas: &Canvas, shape: &RoundedShape, color: Color, clip: ClipRect) {
    if canvas.peek_pixels().is_some() {
        return draw_raster(canvas, shape, color, clip);
    }
    thread_local! {
        static MASK: skia_safe::RuntimeEffect = skia_safe::RuntimeEffect::make_for_shader(
            include_str!("large.sksl"), None,
        ).expect("valid large rounded coverage shader");
    }
    let rect = shape.rect;
    let left = f64::from(rect.x);
    let top = f64::from(rect.y);
    let right = left + f64::from(rect.width);
    let bottom = top + f64::from(rect.height);
    let mut uniforms = [0.0_f32; 16];
    uniforms[..4].copy_from_slice(&[left as f32, top as f32, right as f32, bottom as f32]);
    uniforms[4..8].copy_from_slice(&corners_array(shape.outer));
    if let Some(ring) = shape.ring {
        let w = ring.widths;
        uniforms[8..12].copy_from_slice(&[
            (left + f64::from(w.left)) as f32,
            (top + f64::from(w.top)) as f32,
            (right - f64::from(w.right)) as f32,
            (bottom - f64::from(w.bottom)) as f32,
        ]);
        uniforms[12..].copy_from_slice(&corners_array(ring.inner));
    }
    let bytes = uniforms.map(f32::to_ne_bytes);
    let shader = MASK
        .with(|mask| mask.make_shader(Data::new_copy(bytes.as_flattened()), &[], None))
        .expect("matching large rounded coverage uniforms");
    let saved = canvas.save();
    canvas.clip_shader(shader, None);
    canvas.draw_rect(
        Rect::from_xywh(
            clip.x as f32,
            clip.y as f32,
            clip.width as f32,
            clip.height as f32,
        ),
        &solid_paint(color, 1.0),
    );
    canvas.restore_to_count(saved);
}

const TILE: usize = 128;

struct Outline {
    bounds: [f64; 4],
    radii: [f64; 4],
}

impl Outline {
    fn add_row(&self, x: i32, y: i32, width: usize, sign: f64, differences: &mut [f64; TILE + 2]) {
        let [left, top, right, bottom] = self.bounds;
        let lo = f64::from(y).max(top);
        let hi = (f64::from(y) + 1.0).min(bottom);
        if hi <= lo {
            return;
        }
        let [tl, tr, br, bl] = self.radii;
        let samples = if lo >= top + tl.max(tr) && hi <= bottom - bl.max(br) {
            1
        } else {
            16
        };
        let weight = (hi - lo) / f64::from(samples);
        let inset = |r: f64, h: f64| {
            if h >= r {
                0.0
            } else {
                r - (h * (2.0 * r - h)).sqrt()
            }
        };
        for s in 0..samples {
            let at = lo + (f64::from(s) + 0.5) * weight;
            let start = left + inset(tl, at - top).max(inset(bl, bottom - at));
            let end = right - inset(tr, at - top).max(inset(br, bottom - at));
            if start >= end {
                continue;
            }
            // A fractional span boundary changes coverage in two adjacent
            // columns. A prefix sum resolves all sixteen spans in one row pass.
            for (edge, change) in [(start, sign * weight), (end, -sign * weight)] {
                let edge = (edge - f64::from(x)).clamp(0.0, width as f64);
                let column = edge as usize;
                differences[column] += change * (1.0 - edge.fract());
                differences[column + 1] += change * edge.fract();
            }
        }
    }
}

fn draw_raster(canvas: &Canvas, shape: &RoundedShape, color: Color, clip: ClipRect) {
    let matrix = canvas.local_to_device_as_3x3();
    let left = f64::from(shape.rect.x) + f64::from(matrix.translate_x());
    let top = f64::from(shape.rect.y) + f64::from(matrix.translate_y());
    let right = left + f64::from(shape.rect.width);
    let bottom = top + f64::from(shape.rect.height);
    let outer = Outline {
        bounds: [left, top, right, bottom],
        radii: corners_array(shape.outer).map(f64::from),
    };
    let inner = shape.ring.map(|ring| Outline {
        bounds: [
            left + f64::from(ring.widths.left),
            top + f64::from(ring.widths.top),
            right - f64::from(ring.widths.right),
            bottom - f64::from(ring.widths.bottom),
        ],
        radii: corners_array(ring.inner).map(f64::from),
    });
    let saved = canvas.save();
    canvas.clip_rect(
        Rect::from_xywh(
            clip.x as f32,
            clip.y as f32,
            clip.width as f32,
            clip.height as f32,
        ),
        None,
        false,
    );
    let Some(visible) = canvas.device_clip_bounds() else {
        canvas.restore_to_count(saved);
        return;
    };
    canvas.reset_matrix();
    let paint = solid_paint(color, 1.0);
    for y in (visible.top..visible.bottom).step_by(TILE) {
        for x in (visible.left..visible.right).step_by(TILE) {
            let width = (visible.right - x).min(TILE as i32) as usize;
            let height = (visible.bottom - y).min(TILE as i32) as usize;
            let mut mask = vec![0_u8; width * height];
            for (row, pixels) in mask.chunks_exact_mut(width).enumerate() {
                let mut differences = [0.0; TILE + 2];
                outer.add_row(x, y + row as i32, width, 1.0, &mut differences);
                if let Some(inner) = &inner {
                    inner.add_row(x, y + row as i32, width, -1.0, &mut differences);
                }
                let mut alpha = 0.0;
                for (pixel, delta) in pixels.iter_mut().zip(differences) {
                    alpha += delta;
                    *pixel = (alpha * 255.0).round() as u8;
                }
            }
            let info = ImageInfo::new(
                (width as i32, height as i32),
                ColorType::Alpha8,
                AlphaType::Premul,
                None,
            );
            let image = images::raster_from_data(&info, Data::new_copy(&mask), width)
                .expect("bounded A8 mask");
            canvas.draw_image(&image, (x as f32, y as f32), Some(&paint));
        }
    }
    canvas.restore_to_count(saved);
}
