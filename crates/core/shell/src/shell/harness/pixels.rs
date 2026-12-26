//! Screenshots of the mounted surface and comparison against stored images.

use std::path::Path;

use super::{ComponentHarness, HarnessError};

/// Straight-alpha RGBA pixels, row by row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// How two images differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageDiff {
    /// Pixels where any channel differs by more than the tolerance.
    pub differing: usize,
    pub total: usize,
    /// The largest channel difference anywhere.
    pub max_delta: u8,
}

impl Image {
    pub fn read_png(path: &Path) -> Result<Self, HarnessError> {
        let failed = |error: String| HarnessError::Setup(format!("{}: {error}", path.display()));
        let file = std::fs::File::open(path).map_err(|error| failed(error.to_string()))?;
        let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder
            .read_info()
            .map_err(|error| failed(error.to_string()))?;
        let header = reader.info();
        if u64::from(header.width) * u64::from(header.height) > 32 * 1024 * 1024 {
            return Err(failed("reference exceeds 32 megapixels".into()));
        }
        let mut buffer = vec![0; reader.output_buffer_size()];
        let info = reader
            .next_frame(&mut buffer)
            .map_err(|error| failed(error.to_string()))?;
        buffer.truncate(info.buffer_size());
        let rgba = match info.color_type {
            png::ColorType::Rgba => buffer,
            png::ColorType::Rgb => buffer
                .chunks_exact(3)
                .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
                .collect(),
            other => return Err(failed(format!("unsupported PNG color type {other:?}"))),
        };
        Ok(Self {
            width: info.width,
            height: info.height,
            rgba,
        })
    }

    pub fn write_png(&self, path: &Path) -> Result<(), HarnessError> {
        let failed = |error: String| HarnessError::Setup(format!("{}: {error}", path.display()));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| failed(error.to_string()))?;
        }
        let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))
            .map_err(|error| failed(error.to_string()))?;
        let mut encoder = png::Encoder::new(&mut file, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|error| failed(error.to_string()))?;
        writer
            .write_image_data(&self.rgba)
            .map_err(|error| failed(error.to_string()))?;
        writer.finish().map_err(|error| failed(error.to_string()))?;
        file.persist(path).map_err(|error| failed(error.to_string()))?;
        Ok(())
    }

    /// Compare channel by channel; `None` when the sizes differ.
    pub fn diff(&self, other: &Self, tolerance: u8) -> Option<ImageDiff> {
        if self.width != other.width || self.height != other.height {
            return None;
        }
        let mut diff = ImageDiff {
            differing: 0,
            total: (self.width * self.height) as usize,
            max_delta: 0,
        };
        for (left, right) in self.rgba.chunks_exact(4).zip(other.rgba.chunks_exact(4)) {
            let delta = left
                .iter()
                .zip(right)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            diff.max_delta = diff.max_delta.max(delta);
            if delta > tolerance {
                diff.differing += 1;
            }
        }
        Some(diff)
    }
}

impl ComponentHarness {
    /// The last painted frame of the mounted surface, or of the child
    /// surface `surface` (a popover's, say) when named. A child's image is
    /// its own buffer, padding included; the parent's does not contain it.
    pub fn screenshot(&mut self, surface: Option<&str>) -> Result<Image, HarnessError> {
        self.settle()?;
        let surface = self.resolve_surface(surface)?;
        let runtime = self
            .shell
            .components
            .iter()
            .find(|runtime| runtime.surface_id == self.surface_id)
            .ok_or_else(|| HarnessError::Setup("the mounted surface is gone".into()))?;
        let target = runtime
            .children
            .iter()
            .map(|child| &child.target)
            .find(|target| &*target.surface_id == surface)
            .unwrap_or(&runtime.parent);
        let buffer = target
            .paint_buffer
            .as_ref()
            .and_then(|canvas| canvas.as_raster())
            .ok_or_else(|| {
                HarnessError::Setup("the surface has not painted a raster frame".into())
            })?;
        let (width, height) = (buffer.width(), buffer.height());
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let color = buffer.get_pixel(x, y);
                rgba.extend([color.r, color.g, color.b, color.a]);
            }
        }
        Ok(Image {
            width,
            height,
            rgba,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Image;

    fn image(pixels: &[[u8; 4]]) -> Image {
        Image {
            width: pixels.len() as u32,
            height: 1,
            rgba: pixels.iter().flatten().copied().collect(),
        }
    }

    #[test]
    fn diff_counts_pixels_past_the_tolerance() {
        let reference = image(&[[10, 10, 10, 255], [0, 0, 0, 255]]);
        let actual = image(&[[12, 10, 10, 255], [0, 40, 0, 255]]);
        let diff = reference.diff(&actual, 2).unwrap();
        assert_eq!((diff.differing, diff.max_delta), (1, 40));
        assert!(reference.diff(&image(&[[0; 4]]), 2).is_none());
    }

    #[test]
    fn png_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/shot.png");
        let original = image(&[[1, 2, 3, 4], [250, 128, 0, 255]]);
        original.write_png(&path).unwrap();
        assert_eq!(Image::read_png(&path).unwrap(), original);
    }
}
