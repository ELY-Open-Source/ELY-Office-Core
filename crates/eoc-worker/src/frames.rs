use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use eoc::model::memory::{Category, Scope};

use crate::Error;
use crate::block::Block;
use crate::codec::{Body, Fields};
use crate::wire::{CONTROL_BYTES, MAX_FRAME_BYTES};

pub const MAX_FRAME_PIXEL_BYTES: usize = 64 * 1024 * 1024;
/// Pictures of one view the host may hold without releasing any.
pub const VIEW_FRAMES: usize = 3;
pub const DOCUMENT_VIEWS: usize = 8;
/// Released in place of a picture to give up the whole view.
pub(super) const CLOSE_VIEW: u64 = 0;
const BLOCK: u32 = 64;
const HEAD_BYTES: usize = 12 * 8;
const MAX_AREAS: usize = (MAX_FRAME_BYTES - CONTROL_BYTES - HEAD_BYTES) / 32;

/// Device pixels, from the top left of the view.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Area {
    pub(super) fn bytes(self) -> usize {
        self.width as usize * self.height as usize * 4
    }

    pub(super) fn rows(self, width: u32) -> impl Iterator<Item = Range<usize>> {
        let row = self.width as usize * 4;
        (self.y..self.y + self.height).map(move |y| {
            let start = (y as usize * width as usize + self.x as usize) * 4;
            start..start + row
        })
    }

    fn inside(self, width: u32, height: u32) -> bool {
        self.width != 0
            && self.height != 0
            && self.x.checked_add(self.width).is_some_and(|x| x <= width)
            && self.y.checked_add(self.height).is_some_and(|y| y <= height)
    }
}

/// Everything about a picture except its pixels. Pixels are premultiplied sRGB RGBA8.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FrameInfo {
    pub view: u64,
    pub frame: u64,
    /// The picture the areas change, or `None` when they cover the whole view.
    pub base: Option<u64>,
    pub revision: u64,
    pub calculation: u64,
    pub external: u64,
    pub resources: u64,
    pub width: u32,
    pub height: u32,
    pub areas: Vec<Area>,
}

impl FrameInfo {
    pub(super) fn bytes(&self) -> usize {
        self.areas.iter().map(|area| area.bytes()).sum()
    }

    pub(super) fn encode(&self) -> Vec<u8> {
        let mut body = Body::default()
            .u64(self.view)
            .u64(self.frame)
            .option(self.base)
            .u64(self.revision)
            .u64(self.calculation)
            .u64(self.external)
            .u64(self.resources)
            .u64(u64::from(self.width))
            .u64(u64::from(self.height))
            .u64(self.areas.len() as u64);
        for area in &self.areas {
            for value in [area.x, area.y, area.width, area.height] {
                body = body.u64(u64::from(value));
            }
        }
        body.finish()
    }

    pub(super) fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut fields = Fields(bytes);
        let size =
            |fields: &mut Fields<'_>| u32::try_from(fields.u64()?).map_err(|_| Error::Corrupt);
        let mut info = Self {
            view: fields.u64()?,
            frame: fields.u64()?,
            base: fields.option()?,
            revision: fields.u64()?,
            calculation: fields.u64()?,
            external: fields.u64()?,
            resources: fields.u64()?,
            width: size(&mut fields)?,
            height: size(&mut fields)?,
            areas: Vec::new(),
        };
        pixel_bytes(info.width, info.height).map_err(|_| Error::Corrupt)?;
        for _ in 0..fields.count(MAX_AREAS)? {
            let area = Area {
                x: size(&mut fields)?,
                y: size(&mut fields)?,
                width: size(&mut fields)?,
                height: size(&mut fields)?,
            };
            if !area.inside(info.width, info.height) {
                return Err(Error::Corrupt);
            }
            info.areas.push(area);
        }
        fields.end()?;
        let whole = info.areas == [whole(info.width, info.height)];
        if info.frame == 0 || info.base.is_none() && !whole || info.bytes() > MAX_FRAME_PIXEL_BYTES
        {
            return Err(Error::Corrupt);
        }
        Ok(info)
    }
}

pub(super) fn whole(width: u32, height: u32) -> Area {
    Area {
        x: 0,
        y: 0,
        width,
        height,
    }
}

pub(super) fn pixel_bytes(width: u32, height: u32) -> Result<usize, Error> {
    if width == 0 || height == 0 {
        return Err(Error::Conflict);
    }
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|count| count.checked_mul(4))
        .filter(|&bytes| bytes <= MAX_FRAME_PIXEL_BYTES)
        .ok_or(Error::ResourceLimit)
}

struct Picture {
    width: u32,
    height: u32,
    pixels: Arc<Block>,
}

pub(super) struct Change {
    pub base: Option<u64>,
    pub areas: Vec<Area>,
    pub data: Arc<Block>,
}

/// The pictures of one view that the host has not released.
#[derive(Default)]
pub(super) struct Frames {
    held: BTreeMap<u64, Picture>,
    free: Vec<Arc<Block>>,
    scope: Option<Scope>,
}

impl Frames {
    /// The document of the view pays for its pictures.
    pub(super) fn new(scope: Option<Scope>) -> Self {
        Self {
            scope,
            ..Self::default()
        }
    }

    /// Returns cleared memory that neither the host nor an unfinished stream still uses.
    pub(super) fn buffer(&mut self, bytes: usize) -> Result<Block, Error> {
        if self.held.len() >= VIEW_FRAMES {
            return Err(Error::ResourceLimit);
        }
        let idle = self
            .free
            .iter()
            .position(|buffer| Arc::strong_count(buffer) == 1)
            .and_then(|index| Arc::into_inner(self.free.swap_remove(index)))
            .filter(|buffer| buffer.capacity() >= bytes);
        let mut buffer = match idle {
            Some(buffer) => buffer,
            None => Block::with_capacity(self.scope.as_ref(), Category::SharedMemory, bytes)?,
        };
        buffer.zero(bytes);
        Ok(buffer)
    }

    pub(super) fn recycle(&mut self, buffer: Block) {
        self.keep(Arc::new(buffer));
    }

    fn keep(&mut self, buffer: Arc<Block>) {
        let calm = self
            .scope
            .as_ref()
            .is_none_or(|scope| scope.ledger().pressure().is_none());
        if !calm {
            self.free.clear();
        } else if self.free.len() < VIEW_FRAMES {
            self.free.push(buffer);
        }
    }

    /// Keeps the new picture and returns what the host needs to turn `base` into it.
    pub(super) fn publish(
        &mut self,
        frame: u64,
        base: Option<u64>,
        (width, height): (u32, u32),
        pixels: impl Into<Block>,
    ) -> Result<Change, Error> {
        let pixels = Arc::new(pixels.into());
        let change = base
            .and_then(|id| Some((id, self.held.get(&id)?)))
            .filter(|(_, old)| old.width == width && old.height == height)
            .and_then(|(id, old)| Some((id, damage(&old.pixels, &pixels, width, height)?)));
        let output = match change {
            Some((id, areas)) => {
                let size = areas.iter().map(|area| area.bytes()).sum();
                let mut data = Block::with_capacity(self.scope.as_ref(), Category::Queue, size)?;
                for range in areas.iter().flat_map(|area| area.rows(width)) {
                    data.append(&pixels[range]);
                }
                Change {
                    base: Some(id),
                    areas,
                    data: Arc::new(data),
                }
            }
            None => Change {
                base: None,
                areas: vec![whole(width, height)],
                data: Arc::clone(&pixels),
            },
        };
        self.held.insert(
            frame,
            Picture {
                width,
                height,
                pixels,
            },
        );
        Ok(output)
    }

    pub(super) fn release(&mut self, frame: u64) {
        if let Some(picture) = self.held.remove(&frame) {
            self.keep(picture.pixels);
        }
    }

    pub(super) fn release_all(&mut self) {
        while let Some((_, picture)) = self.held.pop_first() {
            self.keep(picture.pixels);
        }
    }
}

/// Lists the changed blocks, or `None` when sending the whole picture is no larger.
fn damage(old: &[u8], new: &[u8], width: u32, height: u32) -> Option<Vec<Area>> {
    let mut areas: Vec<Area> = Vec::new();
    for y in (0..height).step_by(BLOCK as usize) {
        for x in (0..width).step_by(BLOCK as usize) {
            let block = Area {
                x,
                y,
                width: BLOCK.min(width - x),
                height: BLOCK.min(height - y),
            };
            if block
                .rows(width)
                .all(|range| old[range.clone()] == new[range])
            {
                continue;
            }
            match areas.last_mut() {
                Some(last) if last.y == y && last.x + last.width == x => last.width += block.width,
                _ => areas.push(block),
            }
        }
    }
    let changed: usize = areas.iter().map(|area| area.bytes()).sum();
    (areas.len() <= MAX_AREAS && changed < new.len()).then_some(areas)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (200, 130);

    fn picture(mark: Option<(usize, u8)>) -> Vec<u8> {
        let mut pixels = vec![0; pixel_bytes(SIZE.0, SIZE.1).unwrap()];
        if let Some((at, value)) = mark {
            pixels[at] = value;
        }
        pixels
    }

    #[test]
    fn changes_name_their_base_and_a_missing_base_sends_the_whole_view() {
        let mut frames = Frames::default();
        let Change { base, areas, data } = frames.publish(1, None, SIZE, picture(None)).unwrap();
        assert_eq!((base, areas), (None, vec![whole(SIZE.0, SIZE.1)]));
        assert_eq!(data.len(), picture(None).len());
        let at = (129 * SIZE.0 as usize + 199) * 4;
        let Change { base, areas, data } = frames
            .publish(2, Some(1), SIZE, picture(Some((at, 9))))
            .unwrap();
        let corner = Area {
            x: 192,
            y: 128,
            width: 8,
            height: 2,
        };
        assert_eq!((base, areas), (Some(1), vec![corner]));
        assert_eq!(data.len(), corner.bytes());
        assert_eq!(data[data.len() - 4], 9);
        frames.release(1);
        let Change { base, data, .. } = frames
            .publish(3, Some(1), SIZE, picture(Some((at, 9))))
            .unwrap();
        assert_eq!((base, data.len()), (None, picture(None).len()));
    }

    #[test]
    fn an_unreleased_picture_is_never_reused() {
        let mut frames = Frames::default();
        let bytes = picture(None).len();
        let mut streams = Vec::new();
        for frame in 1..=VIEW_FRAMES as u64 {
            let buffer = frames.buffer(bytes).unwrap();
            streams.push(frames.publish(frame, None, SIZE, buffer).unwrap().data);
        }
        assert!(matches!(frames.buffer(bytes), Err(Error::ResourceLimit)));
        let first = streams.remove(0);
        let address = first.as_ptr();
        frames.release(1);
        let other = frames.buffer(bytes).unwrap();
        assert_ne!(other.as_ptr(), address);
        drop(first);
        let reused = frames.buffer(bytes).unwrap();
        assert_eq!(reused.as_ptr(), address);
    }

    #[test]
    fn picture_metadata_rejects_areas_outside_the_view_and_partial_first_pictures() {
        let info = FrameInfo {
            view: 1,
            frame: 2,
            base: Some(1),
            revision: 3,
            calculation: 4,
            external: 5,
            resources: 6,
            width: 100,
            height: 50,
            areas: vec![Area {
                x: 90,
                y: 40,
                width: 10,
                height: 10,
            }],
        };
        assert_eq!(FrameInfo::decode(&info.encode()).unwrap(), info);
        let mut outside = info.clone();
        outside.areas[0].x = 91;
        let mut wrapped = info.clone();
        wrapped.areas[0].x = u32::MAX;
        let mut partial = info.clone();
        partial.base = None;
        for bad in [outside, wrapped, partial] {
            assert!(matches!(
                FrameInfo::decode(&bad.encode()),
                Err(Error::Corrupt)
            ));
        }
    }
}
