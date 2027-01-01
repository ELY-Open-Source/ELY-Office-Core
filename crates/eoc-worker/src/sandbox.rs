#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
mod linux;
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod macos;
#[cfg(unix)]
#[allow(unsafe_code)]
mod unix;
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;

#[cfg(target_os = "linux")]
pub(super) use linux::{confine, memory};
#[cfg(target_os = "macos")]
pub(super) use macos::{confine, memory};
#[cfg(unix)]
pub(super) use unix::{Inbox, grant, reclaim};
#[cfg(windows)]
pub(super) use windows::{Inbox, confine, grant, memory, reclaim};

/// Rights the worker receives on one open file. It never receives a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Access {
    Read,
    Write,
}
