//! The workspace's files: the notes and files the person sees.
//!
//! Paths are workspace-relative and `/`-separated (`Projects/Log.md`).
//! Hidden folders (`.hnotes`, `.git`, `.trash`…) can't be named, and
//! databases are changed only through [`crate::db`].
//!
//! | To | Permission |
//! |---|---|
//! | read or list notes (`.md`) | `read_notes` (or `read_files`) |
//! | read or list any file | `read_files` |
//! | write notes (`.md`) | `write_notes` (or `write_files`) |
//! | write any file | `write_files` |
//!
//! Plugins can't delete or move workspace files. For your own state, use
//! [`crate::data`].

use crate::{abi, Result};

/// The file's bytes.
pub fn read(path: &str) -> Result<Vec<u8>> {
    // SAFETY: pointers to live, correctly sized buffers.
    abi::call(|| unsafe { abi::file_read(abi::SPACE_WORKSPACE, path.as_ptr(), path.len() as i32) })
}

/// Up to `len` bytes of the file from byte `offset`: fewer at the end of the
/// file, none past it. Works on files of any size (a single [`read`] stops at
/// 32 MiB); one call returns at most 32 MiB. Needs hnotes 0.58 or later.
pub fn read_range(path: &str, offset: u64, len: usize) -> Result<Vec<u8>> {
    range_in(abi::SPACE_WORKSPACE, path, offset, len)
}

/// The file's size and when it last changed, without reading it. Needs
/// hnotes 0.58 or later.
pub fn stat(path: &str) -> Result<Stat> {
    stat_in(abi::SPACE_WORKSPACE, path)
}

/// What [`stat`] tells about a file.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct Stat {
    /// Size in bytes.
    pub size: u64,
    /// Last change, milliseconds since 1970 (0 when the system can't say).
    pub modified_ms: i64,
    /// A folder, not a file.
    pub is_dir: bool,
}

pub(crate) fn range_in(space: i32, path: &str, offset: u64, len: usize) -> Result<Vec<u8>> {
    let offset = i64::try_from(offset).map_err(|_| crate::Error::Invalid("offset is too large".into()))?;
    let len = i32::try_from(len).map_err(|_| crate::Error::TooLarge("one read is at most 32 MiB".into()))?;
    // SAFETY: pointers to live, correctly sized buffers.
    abi::call(|| unsafe { abi::file_read_range(space, path.as_ptr(), path.len() as i32, offset, len) })
}

pub(crate) fn stat_in(space: i32, path: &str) -> Result<Stat> {
    // SAFETY: pointers to live, correctly sized buffers.
    let out = abi::call(|| unsafe { abi::file_stat(space, path.as_ptr(), path.len() as i32) })?;
    Ok(serde_json::from_slice(&out)?)
}

/// The file as text (invalid UTF-8 replaced).
pub fn read_string(path: &str) -> Result<String> {
    Ok(String::from_utf8_lossy(&read(path)?).into_owned())
}

/// Create or replace a file (folders are created). Writing a note tells
/// other plugins and keeps the note's events right.
pub fn write(path: &str, content: impl AsRef<[u8]>) -> Result<()> {
    let c = content.as_ref();
    // SAFETY: pointers to live, correctly sized buffers.
    abi::call(|| unsafe {
        abi::file_write(abi::SPACE_WORKSPACE, path.as_ptr(), path.len() as i32, c.as_ptr(), c.len() as i32)
    })
    .map(drop)
}

/// Files under `folder` (`""` = the whole workspace), workspace-relative,
/// sorted, at most 5,000. Only notes without `read_files`.
pub fn list(folder: &str) -> Result<Vec<String>> {
    // SAFETY: pointers to live, correctly sized buffers.
    let out = abi::call(|| unsafe { abi::file_list(abi::SPACE_WORKSPACE, folder.as_ptr(), folder.len() as i32) })?;
    Ok(serde_json::from_slice(&out)?)
}
