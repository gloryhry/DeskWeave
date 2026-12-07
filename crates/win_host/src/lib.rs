//! Windows integration. Desktop embedding is probed at runtime rather than
//! inferred from a Windows version number. No desktop mutation occurs on import.
#![cfg(windows)]

mod desktop;
mod drop_target;
mod recovery;
mod shell;
mod system;
mod tray;

pub use desktop::*;
pub use drop_target::*;
pub use recovery::*;
pub use shell::*;
pub use system::*;
pub use tray::*;
pub type HostResult<T> = Result<T, String>;

pub(crate) fn wide(value: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    value.as_ref().encode_wide().chain(Some(0)).collect()
}

pub(crate) fn last_error(context: &str) -> String {
    format!("{context}: {}", std::io::Error::last_os_error())
}
