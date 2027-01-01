use std::ptr::null_mut;

// A multiple of every page size and allocation granularity in the supported targets.
const UNIT: usize = 64 * 1024;

// Bytes with an inaccessible page on each side. A read one byte too far stops the process.
pub struct Guarded {
    base: *mut u8,
    pages: usize,
    start: usize,
    len: usize,
}

impl Guarded {
    pub fn new(bytes: &[u8], at_end: bool) -> Self {
        let pages = bytes.len().div_ceil(UNIT).max(1) * UNIT;
        let base = map(pages);
        let start = UNIT + if at_end { pages - bytes.len() } else { 0 };
        // SAFETY: map() made the pages after the first unit writable, and start + len ends within them.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), base.add(start), bytes.len()) };
        Self {
            base,
            pages,
            start,
            len: bytes.len(),
        }
    }

    pub fn bytes(&self) -> &[u8] {
        // SAFETY: new() initialized these bytes. They stay mapped and unchanged while self is borrowed.
        unsafe { std::slice::from_raw_parts(self.base.add(self.start), self.len) }
    }
}

#[cfg(windows)]
fn map(pages: usize) -> *mut u8 {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RESERVE, PAGE_NOACCESS, PAGE_READWRITE, VirtualAlloc,
    };
    // SAFETY: the system picks a free range, and the second call stays inside it.
    unsafe {
        let base = VirtualAlloc(null_mut(), pages + 2 * UNIT, MEM_RESERVE, PAGE_NOACCESS);
        assert!(!base.is_null(), "{}", std::io::Error::last_os_error());
        let data = VirtualAlloc(base.byte_add(UNIT), pages, MEM_COMMIT, PAGE_READWRITE);
        assert!(!data.is_null(), "{}", std::io::Error::last_os_error());
        base.cast()
    }
}

#[cfg(unix)]
fn map(pages: usize) -> *mut u8 {
    // SAFETY: the system picks a free range, and the second call stays inside it.
    unsafe {
        let flags = libc::MAP_PRIVATE | libc::MAP_ANON;
        let base = libc::mmap(null_mut(), pages + 2 * UNIT, libc::PROT_NONE, flags, -1, 0);
        assert!(
            base != libc::MAP_FAILED,
            "{}",
            std::io::Error::last_os_error()
        );
        let access = libc::PROT_READ | libc::PROT_WRITE;
        let status = libc::mprotect(base.byte_add(UNIT), pages, access);
        assert_eq!(status, 0, "{}", std::io::Error::last_os_error());
        base.cast()
    }
}

impl Drop for Guarded {
    fn drop(&mut self) {
        // SAFETY: base is the start of the range from map(), and no borrow of it outlives self.
        #[cfg(windows)]
        let released = unsafe {
            use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};
            VirtualFree(self.base.cast(), 0, MEM_RELEASE) != 0
        };
        // SAFETY: base and the length are those of the range from map(), and no borrow outlives self.
        #[cfg(unix)]
        let released = unsafe { libc::munmap(self.base.cast(), self.pages + 2 * UNIT) == 0 };
        assert!(released, "{} bytes stay mapped", self.pages);
    }
}
