//! Tile geometry for `background-size` and `background-repeat`, following
//! CSS Backgrounds 3 §3.9 and §3.10 with the positioning area at the box
//! origin (`background-position: 0 0`).

use mesh_core_elements::style::{
    BackgroundLength, BackgroundRepeat, BackgroundRepeatMode, BackgroundSize,
};

/// One axis of a tiled background, in device pixels from the box origin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct TileAxis {
    /// Painted length of one tile.
    pub(super) size: f32,
    /// Distance from one tile's start to the next: `size`, plus the gap
    /// `space` leaves between tiles.
    pub(super) step: f32,
    pub(super) repeats: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct TileLayout {
    pub(super) x: TileAxis,
    pub(super) y: TileAxis,
}

impl TileLayout {
    /// One tile exactly covers a `width` × `height` box, so the background
    /// paints as a single image or gradient over the box.
    pub(super) fn covers_box(&self, width: f32, height: f32) -> bool {
        (self.x.size - width).abs() < 0.5 && (self.y.size - height).abs() < 0.5
    }
}

/// Lay out the tiles of a `width` × `height` background box. `intrinsic` is
/// an image's own size in its pixels, which CSS treats as logical pixels;
/// gradients have none. `scale` converts logical to device pixels. `None`
/// when the box or the tile is empty, which paints nothing.
pub(super) fn tile_layout(
    (width, height): (f32, f32),
    intrinsic: Option<(f32, f32)>,
    size: BackgroundSize,
    repeat: BackgroundRepeat,
    scale: f32,
) -> Option<TileLayout> {
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let intrinsic = intrinsic
        .filter(|(w, h)| *w > 0.0 && *h > 0.0)
        .map(|(w, h)| (w * scale, h * scale));
    let ratio = intrinsic.map(|(w, h)| w / h);
    let (mut tile_width, mut tile_height) = match size {
        BackgroundSize::Cover | BackgroundSize::Contain => match ratio {
            None => (width, height),
            Some(ratio) => {
                let by_width = (width, width / ratio);
                let by_height = (height * ratio, height);
                let width_fit_covers = width / ratio >= height;
                if matches!(size, BackgroundSize::Cover) == width_fit_covers {
                    by_width
                } else {
                    by_height
                }
            }
        },
        BackgroundSize::Explicit {
            width: tile_w,
            height: tile_h,
        } => {
            let length = |length: BackgroundLength, basis: f32| match length {
                BackgroundLength::Auto => None,
                BackgroundLength::Px(px) => Some(px * scale),
                BackgroundLength::Percent(percent) => Some(basis * percent / 100.0),
            };
            match (length(tile_w, width), length(tile_h, height)) {
                (Some(w), Some(h)) => (w, h),
                (Some(w), None) => (w, ratio.map_or(height, |ratio| w / ratio)),
                (None, Some(h)) => (ratio.map_or(width, |ratio| h * ratio), h),
                (None, None) => intrinsic.unwrap_or((width, height)),
            }
        }
    };
    if !(tile_width > 0.0 && tile_height > 0.0) || !tile_width.is_finite() || !tile_height.is_finite()
    {
        return None;
    }

    let round = |tile: f32, extent: f32| extent / (extent / tile).round().max(1.0);
    let height_auto = matches!(
        size,
        BackgroundSize::Explicit {
            height: BackgroundLength::Auto,
            ..
        }
    );
    let width_auto = matches!(
        size,
        BackgroundSize::Explicit {
            width: BackgroundLength::Auto,
            ..
        }
    );
    match (repeat.x, repeat.y) {
        (BackgroundRepeatMode::Round, BackgroundRepeatMode::Round) => {
            tile_width = round(tile_width, width);
            tile_height = round(tile_height, height);
        }
        (BackgroundRepeatMode::Round, _) => {
            let rounded = round(tile_width, width);
            if height_auto {
                tile_height *= rounded / tile_width;
            }
            tile_width = rounded;
        }
        (_, BackgroundRepeatMode::Round) => {
            let rounded = round(tile_height, height);
            if width_auto {
                tile_width *= rounded / tile_height;
            }
            tile_height = rounded;
        }
        _ => {}
    }

    let axis = |mode: BackgroundRepeatMode, tile: f32, extent: f32| match mode {
        BackgroundRepeatMode::Repeat | BackgroundRepeatMode::Round => TileAxis {
            size: tile,
            step: tile,
            repeats: true,
        },
        BackgroundRepeatMode::NoRepeat => TileAxis {
            size: tile,
            step: tile,
            repeats: false,
        },
        BackgroundRepeatMode::Space => {
            let count = (extent / tile).floor();
            if count >= 2.0 {
                TileAxis {
                    size: tile,
                    step: tile + (extent - count * tile) / (count - 1.0),
                    repeats: true,
                }
            } else {
                TileAxis {
                    size: tile,
                    step: tile,
                    repeats: false,
                }
            }
        }
    };
    Some(TileLayout {
        x: axis(repeat.x, tile_width, width),
        y: axis(repeat.y, tile_height, height),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repeat(x: BackgroundRepeatMode, y: BackgroundRepeatMode) -> BackgroundRepeat {
        BackgroundRepeat { x, y }
    }

    fn size(value: &str) -> BackgroundSize {
        BackgroundSize::from_css(value).unwrap()
    }

    #[test]
    fn auto_size_is_the_image_size_or_the_whole_box() {
        let image = tile_layout((100.0, 50.0), Some((10.0, 5.0)), size("auto"), repeat(BackgroundRepeatMode::Repeat, BackgroundRepeatMode::Repeat), 2.0).unwrap();
        assert_eq!((image.x.size, image.y.size), (20.0, 10.0));
        assert!(image.x.repeats && image.y.repeats);
        let gradient = tile_layout((100.0, 50.0), None, size("auto"), BackgroundRepeat::default(), 2.0).unwrap();
        assert!(gradient.covers_box(100.0, 50.0));
    }

    #[test]
    fn one_auto_axis_keeps_the_image_ratio_and_a_gradient_takes_the_box() {
        let image = tile_layout((100.0, 50.0), Some((10.0, 5.0)), size("30px"), BackgroundRepeat::default(), 1.0).unwrap();
        assert_eq!((image.x.size, image.y.size), (30.0, 15.0));
        let gradient = tile_layout((100.0, 50.0), None, size("auto 20%"), BackgroundRepeat::default(), 1.0).unwrap();
        assert_eq!((gradient.x.size, gradient.y.size), (100.0, 10.0));
        let explicit = tile_layout((100.0, 50.0), None, size("25% 4px"), BackgroundRepeat::default(), 2.0).unwrap();
        assert_eq!((explicit.x.size, explicit.y.size), (25.0, 8.0));
    }

    #[test]
    fn cover_and_contain_scale_the_image_to_the_box() {
        let cover = tile_layout((100.0, 50.0), Some((10.0, 10.0)), size("cover"), BackgroundRepeat::default(), 1.0).unwrap();
        assert_eq!((cover.x.size, cover.y.size), (100.0, 100.0));
        let contain = tile_layout((100.0, 50.0), Some((10.0, 10.0)), size("contain"), BackgroundRepeat::default(), 1.0).unwrap();
        assert_eq!((contain.x.size, contain.y.size), (50.0, 50.0));
        let gradient = tile_layout((100.0, 50.0), None, size("contain"), BackgroundRepeat::default(), 1.0).unwrap();
        assert!(gradient.covers_box(100.0, 50.0));
    }

    #[test]
    fn space_spreads_whole_tiles_and_falls_back_to_one() {
        let layout = tile_layout((100.0, 30.0), None, size("30px 30px"), repeat(BackgroundRepeatMode::Space, BackgroundRepeatMode::Space), 1.0).unwrap();
        // Three 30px tiles across 100px leave 10px, split into two 5px gaps.
        assert_eq!(layout.x, TileAxis { size: 30.0, step: 35.0, repeats: true });
        // One tile fits vertically, so it does not repeat.
        assert!(!layout.y.repeats);
    }

    #[test]
    fn round_fits_a_whole_number_of_tiles_and_keeps_an_auto_axis_in_ratio() {
        let layout = tile_layout((100.0, 40.0), None, size("30px 10px"), repeat(BackgroundRepeatMode::Round, BackgroundRepeatMode::Round), 1.0).unwrap();
        assert_eq!(layout.x.size, 100.0 / 3.0);
        assert_eq!(layout.y.size, 10.0);
        let image = tile_layout((100.0, 40.0), Some((30.0, 15.0)), size("auto"), repeat(BackgroundRepeatMode::Round, BackgroundRepeatMode::Repeat), 1.0).unwrap();
        assert_eq!(image.x.size, 100.0 / 3.0);
        assert_eq!(image.y.size, 50.0 / 3.0);
    }

    #[test]
    fn empty_boxes_and_tiles_paint_nothing() {
        assert!(tile_layout((0.0, 10.0), None, size("auto"), BackgroundRepeat::default(), 1.0).is_none());
        assert!(tile_layout((10.0, 10.0), None, size("0px 4px"), BackgroundRepeat::default(), 1.0).is_none());
    }
}
