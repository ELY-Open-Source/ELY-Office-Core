use std::mem::{MaybeUninit, align_of, size_of};
use std::{ptr, slice, str};

use crate::abi::*;
use crate::failure::Failure;

const LARGEST: usize = 4096;

/// # Safety
/// Implementors are `repr(C)` without padding, start with `size` and `version` as `u32`, and accept every bit pattern a C caller can store. `BASE` is the size in ABI 1.0.
pub(crate) unsafe trait Versioned: Copy {
    const BASE: usize;
}

macro_rules! versioned {
    ($($name:ident: $base:expr;)*) => {$(
        const _: () = assert!($base % 8 == 0 && size_of::<$name>() % 8 == 0 && $base <= size_of::<$name>());
        // SAFETY: The C layout test proves the header fields, offsets and absence of padding.
        unsafe impl Versioned for $name {
            const BASE: usize = $base;
        }
    )*};
}

versioned! {
    eoc_version_info: 32;
    eoc_error: 112;
    eoc_engine_options: 24;
    eoc_engine_info: 40;
    eoc_subscription_options: 40;
    eoc_probe_info: 32;
    eoc_open_options: 56;
    eoc_document_info: 72;
    eoc_edit: 80;
    eoc_operation: 40;
    eoc_snapshot_info: 40;
    eoc_object_info: 32;
    eoc_cell_result: 40;
    eoc_recalculate_options: 64;
    eoc_task_info: 88;
    eoc_selection: 48;
    eoc_viewport: 72;
    eoc_draw: 72;
    eoc_hit: 32;
    eoc_tile: 48;
    eoc_worker_options: 48;
    eoc_worker_info: 16;
    eoc_worker_state: 32;
    eoc_worker_file_options: 40;
    eoc_worker_document_info: 104;
    eoc_worker_hit: 48;
    eoc_worker_mark: 104;
    eoc_view_info: 64;
    eoc_find_options: 112;
    eoc_worker_clip: 40;
    eoc_clip_part: 40;
    eoc_clip_source: 64;
    eoc_worker_pasted: 56;
    eoc_quotas: 80;
    eoc_engine_usage: 48;
    eoc_task_usage: 32;
    eoc_worker_lost: 48;
}

fn aligned<T>(pointer: *const T) -> Result<(), Failure> {
    if pointer.is_null() {
        return Err(Failure::argument("abi.null_pointer"));
    }
    if !pointer.addr().is_multiple_of(align_of::<T>()) {
        return Err(Failure::argument("abi.unaligned_pointer"));
    }
    Ok(())
}

/// # Safety
/// A non-null aligned pointer must be valid for reading its `size` and `version`.
unsafe fn declared<T: Versioned>(pointer: *const T) -> Result<usize, Failure> {
    aligned(pointer)?;
    // SAFETY: The caller guarantees the two header fields.
    let [size, version] = unsafe { pointer.cast::<[u32; 2]>().read() };
    if version != EOC_STRUCT_VERSION {
        return Err(Failure::new(EOC_VERSION_MISMATCH, "abi.struct_version")
            .versions(u64::from(EOC_STRUCT_VERSION), u64::from(version)));
    }
    let bytes = size as usize;
    if !(T::BASE..=LARGEST).contains(&bytes) || !bytes.is_multiple_of(8) {
        return Err(Failure::argument("abi.struct_size").versions(T::BASE as u64, u64::from(size)));
    }
    Ok(bytes)
}

/// # Safety
/// A non-null aligned pointer must be valid for reading the bytes its `size` declares.
pub(crate) unsafe fn input<T: Versioned>(pointer: *const T) -> Result<T, Failure> {
    // SAFETY: The caller guarantees `size` readable bytes, which include the header.
    let size = unsafe { declared(pointer)? };
    let known = size.min(size_of::<T>());
    let mut value = MaybeUninit::<T>::zeroed();
    // SAFETY: Source and destination hold `known` bytes and do not overlap. The rest of the source is readable.
    let tail = unsafe {
        ptr::copy_nonoverlapping(pointer.cast::<u8>(), value.as_mut_ptr().cast(), known);
        slice::from_raw_parts(pointer.cast::<u8>().add(known), size - known)
    };
    if tail.iter().any(|&byte| byte != 0) {
        return Err(Failure::new(EOC_VERSION_MISMATCH, "abi.unknown_field")
            .versions(size_of::<T>() as u64, size as u64));
    }
    // SAFETY: Every bit pattern is valid, and the bytes that were not copied are zero.
    Ok(unsafe { value.assume_init() })
}

/// # Safety
/// A non-null pointer must be valid for `count` elements spaced by the `size` of the first one.
pub(crate) unsafe fn inputs<T: Versioned>(
    pointer: *const T,
    count: u64,
) -> Result<Vec<T>, Failure> {
    if count == 0 {
        return Ok(Vec::new());
    }
    // SAFETY: The caller guarantees at least one element.
    let stride = unsafe { declared(pointer)? };
    let count = usize::try_from(count)
        .ok()
        .filter(|n| {
            n.checked_mul(stride)
                .is_some_and(|n| n <= isize::MAX as usize)
        })
        .ok_or_else(|| Failure::argument("abi.length"))?;
    let mut values = Vec::new();
    values.try_reserve_exact(count).map_err(Failure::memory)?;
    for index in 0..count {
        let element = pointer
            .cast::<u8>()
            .wrapping_add(index * stride)
            .cast::<T>();
        // SAFETY: The element lies inside the array the caller described.
        let value = unsafe {
            if declared(element)? != stride {
                return Err(Failure::argument("abi.struct_size").edit(index));
            }
            input(element).map_err(|error| error.edit(index))?
        };
        values.push(value);
    }
    Ok(values)
}

/// # Safety
/// A non-null aligned pointer must be valid for reading `T`, a value struct that accepts every bit pattern.
pub(crate) unsafe fn value<T: Copy>(pointer: *const T) -> Result<T, Failure> {
    aligned(pointer)?;
    // SAFETY: The caller guarantees a readable value.
    Ok(unsafe { pointer.read() })
}

/// # Safety
/// A non-null aligned pointer must be valid for reading `count` value structs that accept every bit pattern.
pub(crate) unsafe fn values<T: Copy>(pointer: *const T, count: u64) -> Result<Vec<T>, Failure> {
    if count == 0 {
        return Ok(Vec::new());
    }
    aligned(pointer)?;
    let count = usize::try_from(count)
        .ok()
        .filter(|n| {
            n.checked_mul(size_of::<T>())
                .is_some_and(|n| n <= isize::MAX as usize)
        })
        .ok_or_else(|| Failure::argument("abi.length"))?;
    let mut copied = Vec::new();
    copied.try_reserve_exact(count).map_err(Failure::memory)?;
    // SAFETY: The caller guarantees the range, and its length fits a slice.
    copied.extend_from_slice(unsafe { slice::from_raw_parts(pointer, count) });
    Ok(copied)
}

/// # Safety
/// The bytes must stay readable and unchanged for `'a`, which must end before the exported call returns.
pub(crate) unsafe fn bytes<'a>(pointer: *const u8, length: u64) -> Result<&'a [u8], Failure> {
    if length == 0 {
        return Ok(&[]);
    }
    aligned(pointer)?;
    let length = usize::try_from(length)
        .ok()
        .filter(|&n| n <= isize::MAX as usize)
        .ok_or_else(|| Failure::argument("abi.length"))?;
    // SAFETY: The caller guarantees the range, and its length fits a slice.
    Ok(unsafe { slice::from_raw_parts(pointer, length) })
}

/// # Safety
/// The same as [`bytes`].
pub(crate) unsafe fn text<'a>(pointer: *const c_char, length: u64) -> Result<&'a str, Failure> {
    // SAFETY: The caller guarantees the range.
    let bytes = unsafe { bytes(pointer.cast(), length)? };
    str::from_utf8(bytes)
        .map_err(|error| Failure::argument("abi.utf8").versions(length, error.valid_up_to() as u64))
}

/// A checked output struct. Creating it before the work keeps a bad pointer from losing a result.
pub(crate) struct Output<T> {
    pointer: *mut T,
    size: usize,
}

impl<T: Versioned> Output<T> {
    /// # Safety
    /// A non-null aligned pointer must be valid for reading and writing its `size` until the exported call returns.
    pub(crate) unsafe fn new(pointer: *mut T) -> Result<Self, Failure> {
        // SAFETY: The caller guarantees the header.
        let size = unsafe { declared(pointer.cast_const())? };
        Ok(Self { pointer, size })
    }

    pub(crate) fn write(self, value: T) {
        let known = self.size.min(size_of::<T>());
        // SAFETY: `new` checked the pointer, and its caller keeps `size` bytes writable. `value` does not overlap them.
        unsafe {
            let target = self.pointer.cast::<u8>();
            ptr::copy_nonoverlapping(ptr::from_ref(&value).cast::<u8>(), target, known);
            ptr::write_bytes(target.add(known), 0, self.size - known);
            target
                .cast::<[u32; 2]>()
                .write([known as u32, EOC_STRUCT_VERSION]);
        }
    }
}

/// # Safety
/// A non-null pointer must be valid for writing `count` elements spaced by the `size` of the first one, which all state it.
pub(crate) unsafe fn outputs<T: Versioned>(
    pointer: *mut T,
    count: u64,
) -> Result<Vec<Output<T>>, Failure> {
    let mut places = Vec::new();
    let mut stride = 0;
    for index in 0..count {
        let index = usize::try_from(index).map_err(|_| Failure::argument("abi.length"))?;
        let element = pointer
            .cast::<u8>()
            .wrapping_add(index * stride)
            .cast::<T>();
        // SAFETY: The element lies inside the array the caller described.
        let place = unsafe { Output::new(element) }.map_err(|error| error.edit(index))?;
        if index > 0 && place.size != stride {
            return Err(Failure::argument("abi.struct_size").edit(index));
        }
        stride = place.size;
        places.try_reserve(1).map_err(Failure::memory)?;
        places.push(place);
    }
    Ok(places)
}

/// A checked output value without a size field.
pub(crate) struct Place<T>(*mut T);

impl<T: Copy> Place<T> {
    /// # Safety
    /// A non-null aligned pointer must be valid for writing `T` until the exported call returns.
    pub(crate) unsafe fn new(pointer: *mut T) -> Result<Self, Failure> {
        aligned(pointer)?;
        Ok(Self(pointer))
    }

    pub(crate) fn write(self, value: T) {
        // SAFETY: `new` checked the pointer, and its caller keeps it writable.
        unsafe { self.0.write(value) }
    }
}

/// # Safety
/// A non-null pointer must be valid for writing all `values` until the exported call returns.
pub(crate) unsafe fn fill(pointer: *mut u64, values: &[u64]) {
    if !pointer.is_null() {
        // SAFETY: The caller guarantees room for every value and `check_array` its alignment.
        unsafe { ptr::copy_nonoverlapping(values.as_ptr(), pointer, values.len()) }
    }
}

pub(crate) fn check_array(pointer: *mut u64) -> Result<(), Failure> {
    if pointer.is_null() {
        return Ok(());
    }
    aligned(pointer.cast_const())
}
