use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use crate::storage::durable;

pub(super) fn create_directory(path: &Path) -> io::Result<()> {
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(builder, 0o700);
    builder.create(path)
}

fn private(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    options.read(true).write(true)
}

pub(super) fn create_file(path: &Path) -> io::Result<File> {
    private(&mut OpenOptions::new()).create_new(true).open(path)
}

pub(super) fn open_lock(path: &Path) -> io::Result<File> {
    private(&mut OpenOptions::new())
        .create(true)
        .truncate(false)
        .open(path)
}

pub(super) fn publish(temporary: &Path, path: &Path) -> io::Result<bool> {
    fs::rename(temporary, path)?;
    durable::renamed(path)
}

pub(super) fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Write, flush and read back a file under a temporary name.
pub(super) fn stage(temporary: &Path, bytes: &[u8]) -> io::Result<()> {
    remove(temporary)?;
    let written = create_file(temporary).and_then(|mut out| {
        out.write_all(bytes)?;
        durable::flush(&out)?;
        drop(out);
        if fs::read(temporary)? != bytes {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    });
    if written.is_err() {
        remove(temporary)?;
    }
    written
}

pub(super) fn replace(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    let temporary = path.with_extension("tmp");
    stage(&temporary, bytes)?;
    publish(&temporary, path)
}
