use std::io::{self, Write};

use ::image::codecs::jpeg::{JpegEncoder, PixelDensity};
use ::image::{ExtendedColorType, ImageEncoder, ImageError};

use super::{Format, PageError, PageImage, PixelLayout, Result, checkpoint};

const POLL_BYTES: usize = 64 * 1024;

/// Stops the codec at the next write. Nothing after the stop reaches the stream.
struct Guard<'a> {
    out: &'a mut dyn Write,
    cancelled: &'a mut dyn FnMut() -> bool,
    pending: usize,
    failure: Option<PageError>,
}

impl Write for Guard<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.failure.is_some() {
            return Err(io::ErrorKind::Other.into());
        }
        self.pending += data.len();
        if self.pending >= POLL_BYTES {
            self.pending = 0;
            if (self.cancelled)() {
                self.failure = Some(PageError::Cancelled);
                return Err(io::ErrorKind::Other.into());
            }
        }
        match self.out.write(data) {
            Err(error) if error.kind() != io::ErrorKind::Interrupted => {
                self.failure = Some(PageError::Io(error));
                Err(io::ErrorKind::Other.into())
            }
            result => result,
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

enum Codec {
    Io(io::Error),
    Limit,
}

impl From<png::EncodingError> for Codec {
    fn from(error: png::EncodingError) -> Self {
        match error {
            png::EncodingError::IoError(error) => Self::Io(error),
            _ => Self::Limit,
        }
    }
}

impl From<ImageError> for Codec {
    fn from(error: ImageError) -> Self {
        match error {
            ImageError::IoError(error) => Self::Io(error),
            _ => Self::Limit,
        }
    }
}

impl From<io::Error> for Codec {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

// PNG 3 §§11.3.2.5 and 11.3.4.3 carry the color space and physical density.
fn png(image: &PageImage, out: &mut Guard<'_>) -> std::result::Result<(), Codec> {
    let mut encoder = png::Encoder::new(out, image.width, image.height);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_color(match image.layout {
        PixelLayout::Gray => png::ColorType::Grayscale,
        PixelLayout::GrayAlpha => png::ColorType::GrayscaleAlpha,
        PixelLayout::Rgb => png::ColorType::Rgb,
        PixelLayout::Rgba => png::ColorType::Rgba,
    });
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let density =
        u32::try_from((u64::from(image.dpi) * 10_000 + 127) / 254).map_err(|_| Codec::Limit)?;
    encoder.set_pixel_dims(Some(png::PixelDimensions {
        xppu: density,
        yppu: density,
        unit: png::Unit::Meter,
    }));
    let mut writer = encoder.write_header()?;
    let mut rows = writer.stream_writer()?;
    rows.write_all(&image.pixels)?;
    rows.finish()?;
    writer.finish()?;
    Ok(())
}

// Exif 3 §4.6.5. A little-endian directory whose only content is ColorSpace = sRGB.
fn color_space() -> Vec<u8> {
    let mut data = b"II*\0\x08\0\0\0".to_vec();
    data.extend_from_slice(&[1, 0, 0x69, 0x87, 4, 0, 1, 0, 0, 0, 26, 0, 0, 0, 0, 0, 0, 0]);
    data.extend_from_slice(&[2, 0]);
    data.extend_from_slice(&[0, 0x90, 7, 0, 4, 0, 0, 0]);
    data.extend_from_slice(b"0232");
    data.extend_from_slice(&[1, 0xa0, 3, 0, 1, 0, 0, 0, 1, 0, 0, 0]);
    data.extend_from_slice(&[0; 4]);
    data
}

fn jpeg(
    image: &PageImage,
    quality: u8,
    density: u16,
    out: &mut Guard<'_>,
) -> std::result::Result<(), Codec> {
    let mut encoder = JpegEncoder::new_with_quality(out, quality);
    encoder.set_pixel_density(PixelDensity::dpi(density));
    encoder
        .set_exif_metadata(color_space())
        .map_err(|_| Codec::Limit)?;
    let layout = if image.layout == PixelLayout::Gray {
        ExtendedColorType::L8
    } else {
        ExtendedColorType::Rgb8
    };
    encoder.write_image(&image.pixels, image.width, image.height, layout)?;
    Ok(())
}

pub(super) fn write(
    image: &PageImage,
    format: Format,
    out: &mut dyn Write,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    checkpoint(cancelled)?;
    if image.pixels.len() != image.stride() * image.height as usize {
        return Err(PageError::InvalidPage);
    }
    let mut guard = Guard {
        out,
        cancelled,
        pending: 0,
        failure: None,
    };
    let result = match format {
        Format::Png => png(image, &mut guard),
        Format::Jpeg(quality) => {
            if !(1..=100).contains(&quality) {
                return Err(PageError::InvalidQuality);
            }
            if image.layout.has_alpha() {
                return Err(PageError::Transparency);
            }
            let density = u16::try_from(image.dpi).map_err(|_| PageError::InvalidResolution)?;
            if image.width.max(image.height) > u32::from(u16::MAX) {
                return Err(PageError::Limit);
            }
            jpeg(image, quality, density, &mut guard)
        }
    };
    if let Some(failure) = guard.failure {
        return Err(failure);
    }
    result.map_err(|error| match error {
        Codec::Io(error) => PageError::Io(error),
        Codec::Limit => PageError::Limit,
    })
}
