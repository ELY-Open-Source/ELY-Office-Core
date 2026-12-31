//! Readable memory between two inaccessible regions. Any read or write outside a slice faults.
use std::marker::PhantomData;
use std::ptr::NonNull;

const REGION: usize = 64 * 1024;

pub struct Guarded<T> {
    base: NonNull<u8>,
    items: PhantomData<T>,
}

/// # Safety
/// Every bit pattern of an implementing type must be valid.
pub unsafe trait Plain: Copy {}
unsafe impl Plain for u8 {}
unsafe impl Plain for u64 {}
unsafe impl Plain for f64 {}

#[cfg(windows)]
fn map() -> *mut u8 {
    use windows_sys::Win32::System::Memory::*;
    // SAFETY: a fresh reservation of three regions, of which only the middle one is committed.
    unsafe {
        let base = VirtualAlloc(std::ptr::null(), 3 * REGION, MEM_RESERVE, PAGE_NOACCESS);
        assert!(!base.is_null());
        let middle = VirtualAlloc(base.byte_add(REGION), REGION, MEM_COMMIT, PAGE_READWRITE);
        assert!(!middle.is_null());
        base.cast()
    }
}

#[cfg(unix)]
fn map() -> *mut u8 {
    use libc::*;
    // SAFETY: a fresh anonymous mapping of three regions, of which only the middle one is opened.
    unsafe {
        let flags = MAP_PRIVATE | MAP_ANON;
        let base = mmap(std::ptr::null_mut(), 3 * REGION, PROT_NONE, flags, -1, 0);
        assert_ne!(base, MAP_FAILED);
        assert_eq!(
            mprotect(base.byte_add(REGION), REGION, PROT_READ | PROT_WRITE),
            0
        );
        base.cast()
    }
}

impl<T: Plain> Guarded<T> {
    pub fn new() -> Self {
        Self {
            base: NonNull::new(map()).unwrap(),
            items: PhantomData,
        }
    }

    fn slice(&mut self, offset: usize, len: usize) -> &mut [T] {
        assert!(offset + len * size_of::<T>() <= REGION && offset.is_multiple_of(align_of::<T>()));
        // SAFETY: the checked range lies in the zeroed, writable region owned by self.
        unsafe {
            let first = self.base.as_ptr().add(REGION + offset).cast();
            std::slice::from_raw_parts_mut(first, len)
        }
    }

    /// The first element follows an inaccessible page.
    pub fn head(&mut self, source: &[T]) -> &mut [T] {
        let slice = self.slice(0, source.len());
        slice.copy_from_slice(source);
        slice
    }

    /// The last element precedes an inaccessible page.
    pub fn tail(&mut self, source: &[T]) -> &mut [T] {
        let slice = self.slice(REGION - size_of_val(source), source.len());
        slice.copy_from_slice(source);
        slice
    }
}

impl<T> Drop for Guarded<T> {
    fn drop(&mut self) {
        // SAFETY: the mapping came from `map`, and no slice outlives self.
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Memory::*;
            assert_ne!(VirtualFree(self.base.as_ptr().cast(), 0, MEM_RELEASE), 0);
        }
        // SAFETY: as above, with the full mapped length.
        #[cfg(unix)]
        unsafe {
            assert_eq!(libc::munmap(self.base.as_ptr().cast(), 3 * REGION), 0);
        }
    }
}
