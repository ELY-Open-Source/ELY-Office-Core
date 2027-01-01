// libFuzzer supplies main. It calls these three functions from one thread.
use std::sync::OnceLock;

use super::run::{Case, attempt, blank, known};
use super::targets::{TARGETS, Target};
use super::{mutate, rng::Rng};

fn target() -> &'static Target {
    static CHOSEN: OnceLock<&'static Target> = OnceLock::new();
    CHOSEN.get_or_init(|| {
        let name = std::env::var("EOC_ROBUST_TARGET").expect("EOC_ROBUST_TARGET");
        TARGETS
            .iter()
            .find(|target| target.name == name)
            .expect("no such target")
    })
}

#[unsafe(no_mangle)]
extern "C" fn LLVMFuzzerInitialize(_: *mut i32, _: *mut *mut *mut i8) -> i32 {
    target();
    0
}

#[unsafe(no_mangle)]
extern "C" fn LLVMFuzzerTestOneInput(data: *const u8, size: usize) -> i32 {
    let bytes = if size == 0 {
        Vec::new()
    } else {
        // SAFETY: libFuzzer passes size initialized bytes that stay unchanged during this call.
        unsafe { std::slice::from_raw_parts(data, size) }.to_vec()
    };
    let case = Case {
        bytes,
        ..blank(target())
    };
    if let Err(failure) = attempt(target(), &case)
        && failure.starts_with("FAILED")
        && !known(target(), &failure)
    {
        std::process::abort();
    }
    0
}

#[unsafe(no_mangle)]
extern "C" fn LLVMFuzzerCustomMutator(
    data: *mut u8,
    size: usize,
    limit: usize,
    seed: u32,
) -> usize {
    // SAFETY: libFuzzer lends a buffer of limit bytes for this call, of which size are initialized.
    let mut bytes = unsafe { std::slice::from_raw_parts(data, size) }.to_vec();
    mutate::step(&mut Rng::new(u64::from(seed)), &mut bytes);
    if bytes.len() > limit {
        return size;
    }
    // SAFETY: the copy fits in the limit bytes above, and bytes is a separate allocation.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len()) };
    bytes.len()
}
