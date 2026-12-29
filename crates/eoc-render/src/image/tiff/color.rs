use tiff::tags::{ExtraSamples, PhotometricInterpretation as Photo, SampleFormat, Tag, Type};

use super::{ImageError, Reader};
use ImageError::{InvalidData, Unsupported};

enum Space {
    Gray,
    WhiteIsZero,
    Palette(Vec<u16>),
    Rgb,
    Cmyk,
    YCbCr,
}

pub(super) struct Color {
    space: Space,
    alpha: ExtraSamples,
    channels: usize,
    depth: usize,
    max: f64,
}

fn palette(reader: &mut Reader<'_>, depth: usize) -> Result<Vec<u16>, ImageError> {
    let entry = reader
        .image_ifd()
        .find_entry(Tag::ColorMap)
        .ok_or(InvalidData)?;
    if entry.field_type() != Type::SHORT || entry.count() != 3 << depth {
        return Err(InvalidData);
    }
    Ok(reader.get_tag_u16_vec(Tag::ColorMap)?)
}

impl Color {
    pub(super) fn new(reader: &mut Reader<'_>, photo: Photo) -> Result<Self, ImageError> {
        let color = reader.colortype()?;
        let depth = usize::from(color.bit_depth());
        let channels = usize::from(color.num_samples());
        let format = reader.image_buffer_layout()?.sample_format;
        let max = match (format, depth) {
            (SampleFormat::Uint, 1 | 2 | 4 | 8 | 16 | 32) => ((1u64 << depth) - 1) as f64,
            (SampleFormat::IEEEFP, 32 | 64) => 1.0,
            _ => return Err(Unsupported),
        };
        let (space, components) = match photo {
            Photo::BlackIsZero => (Space::Gray, 1),
            Photo::WhiteIsZero => (Space::WhiteIsZero, 1),
            Photo::RGBPalette if depth <= 16 => (Space::Palette(palette(reader, depth)?), 1),
            Photo::RGB => (Space::Rgb, 3),
            Photo::CMYK => {
                if reader
                    .find_tag_unsigned::<u16>(Tag::Unknown(332))?
                    .unwrap_or(1)
                    != 1
                {
                    return Err(Unsupported);
                }
                (Space::Cmyk, 4)
            }
            Photo::YCbCr if depth == 8 => (Space::YCbCr, 3),
            _ => return Err(Unsupported),
        };
        let extra = reader
            .find_tag_unsigned_vec::<u16>(Tag::ExtraSamples)?
            .unwrap_or_default();
        let alpha = match extra.as_slice() {
            [] if channels == components => ExtraSamples::Unspecified,
            [] if channels == components + 1 => ExtraSamples::UnassociatedAlpha,
            [0] if channels == components || channels == components + 1 => {
                ExtraSamples::Unspecified
            }
            [1] if channels == components + 1 => ExtraSamples::AssociatedAlpha,
            [2] if channels == components + 1 => ExtraSamples::UnassociatedAlpha,
            _ => return Err(Unsupported),
        };
        Ok(Self {
            space,
            alpha,
            channels,
            depth,
            max,
        })
    }

    fn sample(&self, row: &[u8], index: usize) -> f64 {
        let offset = index * self.depth / 8;
        let bytes = &row[offset..];
        match self.depth {
            1 | 2 | 4 => {
                let shift = 8 - self.depth - index * self.depth % 8;
                f64::from((bytes[0] >> shift) & self.max as u8)
            }
            8 => f64::from(bytes[0]),
            16 => f64::from(u16::from_ne_bytes([bytes[0], bytes[1]])),
            32 if self.max > 1.0 => f64::from(u32::from_ne_bytes(bytes[..4].try_into().unwrap())),
            32 => f64::from(f32::from_ne_bytes(bytes[..4].try_into().unwrap())),
            _ => f64::from_ne_bytes(bytes[..8].try_into().unwrap()),
        }
    }

    pub(super) fn pixel(&self, row: &[u8], x: usize, plane_stride: usize) -> [u8; 4] {
        let raw = |channel: usize| {
            if plane_stride == 0 {
                self.sample(row, x * self.channels + channel)
            } else {
                self.sample(&row[channel * plane_stride..], x)
            }
        };
        let alpha = if self.alpha == ExtraSamples::Unspecified {
            1.0
        } else {
            raw(self.channels - 1) / self.max
        };
        let factor = if self.alpha == ExtraSamples::AssociatedAlpha {
            if alpha <= 0.0 {
                return [0; 4];
            }
            1.0 / alpha
        } else {
            1.0
        };
        let component = |i| (raw(i) / self.max * factor).clamp(0.0, 1.0);
        let [r, g, b] = match &self.space {
            Space::Gray => [component(0); 3],
            Space::WhiteIsZero => [1.0 - component(0); 3],
            Space::Palette(map) => {
                let index = raw(0) as usize;
                [0, 1, 2].map(|i| f64::from(map[index + i * (map.len() / 3)]) / 65535.0 * factor)
            }
            Space::Rgb => [component(0), component(1), component(2)],
            Space::Cmyk => {
                let light = 1.0 - component(3);
                [0, 1, 2].map(|i| (1.0 - component(i)) * light)
            }
            Space::YCbCr => {
                let y = raw(0);
                let cb = raw(1) - 128.0;
                let cr = raw(2) - 128.0;
                [
                    y + 1.402 * cr,
                    y - 0.344136 * cb - 0.714136 * cr,
                    y + 1.772 * cb,
                ]
                .map(|v| v / 255.0)
            }
        };
        [r, g, b, alpha].map(|v| (v * 255.0).round() as u8)
    }
}
