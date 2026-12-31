mod color;
mod source;

#[cfg(test)]
mod tests;

use std::io::Cursor;

use ::image::{ImageFormat, ImageReader};
use eoc_model::memory::{self, Category};
use tiff::TiffError;
use tiff::decoder::{ChunkType, Decoder};
use tiff::tags::{CompressionMethod, Tag};

use super::{ImageError, ImagePage, MAX_PIXEL_BYTES, pixel_bytes};
use ImageError::{InvalidData, ResourceLimit, Unsupported};
use color::Color;
use source::Source;

type Reader<'a> = Decoder<Source<'a>>;

impl From<TiffError> for ImageError {
    fn from(error: TiffError) -> Self {
        match error {
            TiffError::UnsupportedError(_) => Unsupported,
            TiffError::LimitsExceeded | TiffError::IntSizeError => ResourceLimit,
            _ => InvalidData,
        }
    }
}

struct Chunks {
    offsets: Vec<u64>,
    lengths: Vec<u64>,
    embedded: Option<ImageFormat>,
    reverse: bool,
}

impl Chunks {
    fn new(reader: &mut Reader<'_>) -> Result<Self, ImageError> {
        let (offsets, lengths) = match reader.get_chunk_type() {
            ChunkType::Strip => (Tag::StripOffsets, Tag::StripByteCounts),
            ChunkType::Tile => (Tag::TileOffsets, Tag::TileByteCounts),
        };
        let compression = CompressionMethod::from_u16_exhaustive(
            reader.find_tag_unsigned(Tag::Compression)?.unwrap_or(1),
        );
        let embedded = match compression {
            CompressionMethod::ModernJPEG => Some(ImageFormat::Jpeg),
            CompressionMethod::WebP => Some(ImageFormat::WebP),
            CompressionMethod::None
            | CompressionMethod::LZW
            | CompressionMethod::Deflate
            | CompressionMethod::OldDeflate
            | CompressionMethod::PackBits
            | CompressionMethod::Fax4 => None,
            _ => return Err(Unsupported),
        };
        let reverse = match reader
            .find_tag_unsigned::<u16>(Tag::FillOrder)?
            .unwrap_or(1)
        {
            1 => false,
            2 if reader.colortype()?.bit_depth() == 1 => true,
            2 => return Err(Unsupported),
            _ => return Err(InvalidData),
        };
        Ok(Self {
            offsets: reader.get_tag_u64_vec(offsets)?,
            lengths: reader.get_tag_u64_vec(lengths)?,
            embedded,
            reverse,
        })
    }

    fn read<'a>(
        &self,
        data: &'a [u8],
        reader: &mut Reader<'a>,
        index: usize,
        buffer: &mut [u8],
    ) -> Result<(), ImageError> {
        let start = *self.offsets.get(index).ok_or(InvalidData)?;
        let length = *self.lengths.get(index).ok_or(InvalidData)?;
        let end = start.checked_add(length).ok_or(InvalidData)?;
        if start == 0 || length == 0 || end > data.len() as u64 {
            return Err(InvalidData);
        }
        let index = u32::try_from(index).map_err(|_| ResourceLimit)?;
        if let Some(format) = self.embedded {
            let chunk = Cursor::new(&data[start as usize..end as usize]);
            let dimensions = ImageReader::with_format(chunk, format)
                .into_dimensions()
                .map_err(|e| match e {
                    ::image::ImageError::Limits(_) => ResourceLimit,
                    ::image::ImageError::Unsupported(_) => Unsupported,
                    _ => InvalidData,
                })?;
            pixel_bytes(dimensions.0, dimensions.1)?;
            let expected = match reader.get_chunk_type() {
                ChunkType::Strip => reader.chunk_data_dimensions(index),
                ChunkType::Tile => reader.chunk_dimensions(),
            };
            if dimensions != expected {
                return Err(InvalidData);
            }
        }
        reader.inner().restrict(data, end as usize, self.reverse);
        reader.read_chunk_bytes(index, buffer)?;
        Ok(())
    }
}

struct Canvas {
    image: ImagePage,
    orientation: u16,
}

impl Canvas {
    fn new(width: u32, height: u32, orientation: u16) -> Result<Self, ImageError> {
        let (width, height) = match orientation {
            1..=4 => (width, height),
            5..=8 => (height, width),
            _ => return Err(InvalidData),
        };
        let len = pixel_bytes(width, height)?;
        let (mut rgba, room) = memory::scratch(Category::Decode, len)?;
        memory::pledge(room);
        rgba.resize(len, 0);
        Ok(Self {
            image: ImagePage {
                width,
                height,
                rgba,
            },
            orientation,
        })
    }

    fn set(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        let (mut x, mut y) = if self.orientation >= 5 {
            (y, x)
        } else {
            (x, y)
        };
        if matches!(self.orientation, 2 | 3 | 6 | 7) {
            x = self.image.width - 1 - x;
        }
        if matches!(self.orientation, 3 | 4 | 7 | 8) {
            y = self.image.height - 1 - y;
        }
        let offset = (y * self.image.width + x) as usize * 4;
        self.image.rgba[offset..offset + 4].copy_from_slice(&rgba);
    }
}

pub(super) fn decode(data: &[u8], page: u32) -> Result<(ImagePage, u32), ImageError> {
    let (mut reader, photo, total) = source::open(data, page)?;
    let (width, height) = reader.dimensions()?;
    let orientation = reader.find_tag_unsigned(Tag::Orientation)?.unwrap_or(1);
    let color = Color::new(&mut reader, photo)?;
    let chunks = Chunks::new(&mut reader)?;
    let (chunk_width, chunk_height) = reader.chunk_dimensions();
    let tiled = reader.get_chunk_type() == ChunkType::Tile;
    if tiled {
        pixel_bytes(chunk_width, chunk_height)?;
    }
    let columns = width.div_ceil(chunk_width);
    let units = columns * height.div_ceil(chunk_height);
    let planes = reader.image_buffer_layout()?.planes;
    let mut canvas = Canvas::new(width, height, orientation)?;
    let mut buffer = Vec::new();
    let mut _room = memory::Charge::default();
    for unit in 0..units {
        let left = unit % columns * chunk_width;
        let top = unit / columns * chunk_height;
        let (w, h) = reader.chunk_data_dimensions(unit);
        let layout = reader.image_chunk_buffer_layout(unit)?;
        let row = layout.row_stride.ok_or(InvalidData)?.get();
        // Planar tiles can include bottom padding in the later planes.
        let rows = if tiled && planes > 1 { chunk_height } else { h };
        let stride = row.checked_mul(rows as usize).ok_or(ResourceLimit)?;
        let len = stride
            .checked_mul(planes)
            .filter(|&n| n <= MAX_PIXEL_BYTES)
            .ok_or(ResourceLimit)?;
        if len > buffer.capacity() {
            (buffer, _room) = memory::vector(Category::Scratch, len)?;
        }
        buffer.resize(len, 0);
        for (plane, bytes) in buffer.chunks_exact_mut(stride).enumerate() {
            let index = unit as usize + plane * units as usize;
            chunks.read(data, &mut reader, index, bytes)?;
        }
        let plane_stride = if planes > 1 { stride } else { 0 };
        for y in 0..h {
            let pixels = &buffer[y as usize * row..];
            for x in 0..w {
                canvas.set(
                    left + x,
                    top + y,
                    color.pixel(pixels, x as usize, plane_stride),
                );
            }
        }
    }
    Ok((canvas.image, total))
}
