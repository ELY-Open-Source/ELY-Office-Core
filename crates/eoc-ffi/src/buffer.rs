use eoc::render::CpuTile;

use crate::abi::*;
use crate::failure::guard;
use crate::raw::Place;
use crate::registry;

pub(crate) enum Buffer {
    Bytes(Vec<u8>),
    Tile(Box<CpuTile>),
}

impl Buffer {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Bytes(bytes) => bytes,
            Self::Tile(tile) => tile.pixels(),
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_buffer_data(buffer: eoc_buffer, bytes: *mut eoc_bytes) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable value.
        let output = unsafe { Place::new(bytes)? };
        let buffer = registry::get::<Buffer>(buffer)?;
        let data = buffer.bytes();
        // The registry keeps the allocation, which nobody changes, until the handle is released.
        output.write(eoc_bytes {
            data: data.as_ptr(),
            length: data.len() as u64,
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_buffer_release(buffer: eoc_buffer) -> eoc_status {
    guard(|| registry::remove::<Buffer>(buffer).map(drop))
}
