//! The C ABI of ELY Office Core. `include/eoc.h` holds the contract of every exported function.
#![allow(clippy::missing_safety_doc)]

#[cfg(not(panic = "unwind"))]
compile_error!("panics must unwind to be stopped at the C boundary");
#[cfg(not(target_pointer_width = "64"))]
compile_error!("eoc.h describes 64-bit targets only");

mod abi;
mod buffer;
mod document;
mod engine;
mod failure;
mod find;
mod input;
mod operation;
mod quota;
mod raw;
mod registry;
mod snapshot;
mod task;
mod view;
mod worker;

pub use abi::*;
pub use buffer::*;
pub use document::*;
pub use engine::*;
pub use find::*;
pub use input::*;
pub use operation::*;
pub use quota::*;
pub use snapshot::*;
pub use task::*;
pub use view::*;
pub use worker::*;

use failure::guard;
use raw::Output;

const PRODUCT: &str = env!("CARGO_PKG_VERSION");

#[unsafe(no_mangle)]
pub extern "C" fn eoc_abi_version() -> u32 {
    EOC_ABI_VERSION
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_version(info: *mut eoc_version_info) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(info)? };
        output.write(eoc_version_info {
            size: 0,
            version: 0,
            abi_major: EOC_ABI_VERSION >> 16,
            abi_minor: EOC_ABI_VERSION & 0xffff,
            product: eoc_text {
                data: PRODUCT.as_ptr().cast(),
                length: PRODUCT.len() as u64,
            },
            features: (EOC_FEATURE_DOCUMENTS
                | EOC_FEATURE_VIEWS
                | EOC_FEATURE_CPU_TILES
                | EOC_FEATURE_CALCULATION
                | EOC_FEATURE_WORKERS
                | EOC_FEATURE_QUOTAS
                | EOC_FEATURE_FIND
                | EOC_FEATURE_COMPOSITION
                | EOC_FEATURE_CLIPBOARD
                | EOC_FEATURE_OPERATIONS)
                .into(),
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_last_error(error: *mut eoc_error) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(error)? };
        output.write(failure::last());
        Ok(())
    })
}
