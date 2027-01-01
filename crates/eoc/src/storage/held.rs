use std::fs::File;
use std::ops::Deref;

/// A locked file that is unlocked before it is closed.
///
/// A process started by another thread can hold a copy of the handle for a moment, and closing
/// alone would leave the lock in place until that copy is gone as well.
#[derive(Debug)]
pub(crate) struct Held(File);

impl Held {
    /// `file` has been locked by the caller.
    pub fn new(file: File) -> Self {
        Self(file)
    }
}

impl Deref for Held {
    type Target = File;

    fn deref(&self) -> &File {
        &self.0
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Err(error) = self.0.unlock() {
            eprintln!("stage=file_unlock code={error:?}");
        }
    }
}
