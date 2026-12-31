use std::sync::Arc;

use crate::codec::Body;
use crate::frames::{FrameInfo, pixel_bytes};
use crate::link::{Link, Transfer};
use crate::wire::{Frame, Op};
use crate::{Error, Failure};

/// The part of a document to draw, in device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewRequest {
    pub view: u64,
    pub revision: u64,
    pub width: u32,
    pub height: u32,
    /// Device pixels per logical pixel, including the zoom.
    pub scale: f64,
    pub scroll: u32,
}

/// Holds one picture in the worker. Dropping it lets the worker reuse the memory.
struct Hold {
    link: Arc<Link>,
    release: Frame,
}

impl Drop for Hold {
    fn drop(&mut self) {
        // Without a link the worker has already forgotten the picture.
        let _ = self.link.notice(self.release.clone());
    }
}

/// A picture on its way. Its pixels arrive only as fast as they are read.
pub struct FrameUpdate {
    pub info: FrameInfo,
    transfer: Transfer,
    hold: Hold,
}

impl FrameUpdate {
    pub(super) fn new(
        link: Arc<Link>,
        generation: u128,
        (session, document, request): (u128, u64, u64),
        info: FrameInfo,
    ) -> Result<Self, Error> {
        let mut release = Frame::new(Op::Release, request, generation);
        release.session = session;
        release.document = document;
        release.payload = Body::default().u64(info.view).u64(info.frame).finish();
        let total = info.bytes() as u64;
        Ok(Self {
            info,
            transfer: Transfer::new(Arc::clone(&link), generation, (session, request), total)?,
            hold: Hold { link, release },
        })
    }

    pub fn transfer(&self) -> &Transfer {
        &self.transfer
    }
}

/// The host's copy of one view. It changes only when a complete update has arrived.
#[derive(Default)]
pub struct Surface {
    shown: Option<(FrameInfo, Hold)>,
    pixels: Vec<u8>,
}

impl Surface {
    pub fn info(&self) -> Option<&FrameInfo> {
        self.shown.as_ref().map(|(info, _)| info)
    }

    /// Premultiplied sRGB RGBA8, row by row without padding.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Gives up the picture. The next update covers the whole view.
    pub fn discard(&mut self) {
        self.shown = None;
        self.pixels.clear();
    }

    /// Numbers of pictures repeat in another process, so a base counts only on its own link.
    pub(super) fn base(&self, link: &Arc<Link>, view: u64) -> Option<u64> {
        self.shown
            .as_ref()
            .filter(|(info, hold)| info.view == view && Arc::ptr_eq(&hold.link, link))
            .map(|(info, _)| info.frame)
    }

    /// Applies an update to the picture it was made from. Any other base is refused unchanged.
    pub fn apply(&mut self, update: FrameUpdate) -> Result<(), Failure> {
        let FrameUpdate {
            info,
            transfer,
            hold,
        } = update;
        let base = self.base(&hold.link, info.view);
        if info.base.is_some() && info.base != base {
            return Err(Error::StaleRevision.into());
        }
        let data = transfer.read_to_end()?;
        let size = pixel_bytes(info.width, info.height)?;
        if info.base.is_none() {
            self.pixels = data;
        } else {
            if self.pixels.len() != size {
                return Err(Error::Corrupt.into());
            }
            let mut rest = data.as_slice();
            for range in info.areas.iter().flat_map(|area| area.rows(info.width)) {
                let (row, tail) = rest.split_at_checked(range.len()).ok_or(Error::Corrupt)?;
                self.pixels[range].copy_from_slice(row);
                rest = tail;
            }
        }
        self.shown = Some((info, hold));
        Ok(())
    }
}
