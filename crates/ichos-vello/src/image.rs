//! Bitmap artwork for skins: photographed wood, switches and the like.

use std::sync::Arc;
use vello::peniko::{self, Blob, ImageAlphaType, ImageData, ImageFormat};

/// A decoded image, cheap to clone. Draw it with
/// [`Painter::image`](crate::Painter::image) or fill a shape with it using
/// [`Painter::fill_image`](crate::Painter::fill_image).
#[derive(Clone)]
pub struct Image {
    pub(crate) data: ImageData,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Image")
            .field("width", &self.data.width)
            .field("height", &self.data.height)
            .finish()
    }
}

impl Image {
    /// Decodes a PNG. Returns `None` if it isn't one.
    pub fn from_png(bytes: &[u8]) -> Option<Self> {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().ok()?;
        let mut buf = vec![0; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut buf).ok()?;
        let pixels = &buf[..info.buffer_size()];
        let rgba: Vec<u8> = match info.color_type {
            png::ColorType::Rgba => pixels.to_vec(),
            png::ColorType::Rgb => pixels
                .chunks(3)
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            png::ColorType::GrayscaleAlpha => pixels
                .chunks(2)
                .flat_map(|p| [p[0], p[0], p[0], p[1]])
                .collect(),
            png::ColorType::Grayscale => pixels.iter().flat_map(|g| [*g, *g, *g, 255]).collect(),
            png::ColorType::Indexed => return None,
        };
        Some(Self {
            data: ImageData {
                data: Blob::new(Arc::new(rgba)),
                format: ImageFormat::Rgba8,
                alpha_type: ImageAlphaType::Alpha,
                width: info.width,
                height: info.height,
            },
        })
    }

    /// An image from RGBA bytes, four to a pixel, row by row from the top (its
    /// alpha not premultiplied). Returns `None` if there aren't
    /// `width * height` pixels.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        if width == 0 || rgba.len() != width as usize * height as usize * 4 {
            return None;
        }
        Some(Self {
            data: ImageData {
                data: Blob::new(Arc::new(rgba)),
                format: ImageFormat::Rgba8,
                alpha_type: ImageAlphaType::Alpha,
                width,
                height,
            },
        })
    }

    pub fn width(&self) -> u32 {
        self.data.width
    }

    pub fn height(&self) -> u32 {
        self.data.height
    }

    /// Width over height.
    pub fn aspect(&self) -> f32 {
        self.data.width as f32 / self.data.height.max(1) as f32
    }

    pub(crate) fn brush(&self, extend: peniko::Extend) -> peniko::ImageBrush {
        peniko::ImageBrush::new(self.data.clone()).with_extend(extend)
    }
}
