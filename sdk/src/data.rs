//! Your plugin's own files: state, caches, cursors. Kept per workspace in
//! `.hnotes/plugins/<your id>/` (not in git, not shown to the person).
//! Needs the `plugin_storage` permission. Paths are relative to that folder.
//!
//! Two calls of your plugin can run at once (a schedule tick and a command,
//! say). A plain read, change and [`write`] can then lose the other call's
//! change. [`update`] and [`update_json`] can't: they write only if the file
//! is still what they read, and otherwise read it again and redo the change.
//! They need hnotes 0.57 or later.

use crate::{abi, Error, Result};

/// The file's bytes.
pub fn read(path: &str) -> Result<Vec<u8>> {
    // SAFETY: pointers to live, correctly sized buffers.
    abi::call(|| unsafe { abi::file_read(abi::SPACE_DATA, path.as_ptr(), path.len() as i32) })
}

/// Up to `len` bytes from byte `offset` (see [`crate::files::read_range`]).
/// Needs hnotes 0.58 or later.
pub fn read_range(path: &str, offset: u64, len: usize) -> Result<Vec<u8>> {
    crate::files::range_in(abi::SPACE_DATA, path, offset, len)
}

/// The file's size and last change (see [`crate::files::stat`]). Needs
/// hnotes 0.58 or later.
pub fn stat(path: &str) -> Result<crate::files::Stat> {
    crate::files::stat_in(abi::SPACE_DATA, path)
}

/// The file as text (invalid UTF-8 replaced).
pub fn read_string(path: &str) -> Result<String> {
    Ok(String::from_utf8_lossy(&read(path)?).into_owned())
}

/// The file parsed as JSON, or `None` when it doesn't exist yet.
pub fn read_json<T: serde::de::DeserializeOwned>(path: &str) -> Result<Option<T>> {
    match read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(e) if e.is_not_found() => Ok(None),
        Err(e) => Err(e),
    }
}

/// Create or replace a file (folders are created).
pub fn write(path: &str, content: impl AsRef<[u8]>) -> Result<()> {
    let c = content.as_ref();
    // SAFETY: pointers to live, correctly sized buffers.
    abi::call(|| unsafe {
        abi::file_write(abi::SPACE_DATA, path.as_ptr(), path.len() as i32, c.as_ptr(), c.len() as i32)
    })
    .map(drop)
}

/// Write `value` as JSON.
pub fn write_json(path: &str, value: &impl serde::Serialize) -> Result<()> {
    write(path, serde_json::to_vec(value)?)
}

/// Files under `folder` (`""` = all), relative to your data folder.
pub fn list(folder: &str) -> Result<Vec<String>> {
    // SAFETY: pointers to live, correctly sized buffers.
    let out = abi::call(|| unsafe { abi::file_list(abi::SPACE_DATA, folder.as_ptr(), folder.len() as i32) })?;
    Ok(serde_json::from_slice(&out)?)
}

/// Delete a file (no error if it's already gone).
pub fn delete(path: &str) -> Result<()> {
    // SAFETY: pointers to live, correctly sized buffers.
    abi::call(|| unsafe { abi::file_delete(abi::SPACE_DATA, path.as_ptr(), path.len() as i32) }).map(drop)
}

/// The host's "the file changed since it was read" answer.
const CONFLICT: i64 = -7;
/// How many times [`update`] redoes a change before giving up.
const UPDATE_TRIES: usize = 32;

/// Replace the file with `new`, but only if it still holds `expected`
/// (`None`: only if it doesn't exist yet). `Ok(false)` when it doesn't: read
/// it again and decide anew. Needs hnotes 0.57 or later.
pub fn swap(path: &str, expected: Option<&[u8]>, new: impl AsRef<[u8]>) -> Result<bool> {
    let n = new.as_ref();
    let (op, ol) = match expected {
        Some(e) => (e.as_ptr(), e.len() as i32),
        None => (std::ptr::null(), -1),
    };
    // SAFETY: pointers to live, correctly sized buffers (or length -1).
    let v = unsafe {
        abi::file_swap(abi::SPACE_DATA, path.as_ptr(), path.len() as i32, op, ol, n.as_ptr(), n.len() as i32)
    };
    if v == CONFLICT {
        return Ok(false);
    }
    abi::take(v).map(|_| true)
}

/// Change a file without losing a change another call makes at the same
/// time. `change` gets the file's bytes (`None` when it doesn't exist yet)
/// and returns the new bytes; when another call wrote the file in between,
/// it runs again on the newer bytes. Returns what was written.
pub fn update(path: &str, mut change: impl FnMut(Option<&[u8]>) -> Result<Vec<u8>>) -> Result<Vec<u8>> {
    for _ in 0..UPDATE_TRIES {
        let current = match read(path) {
            Ok(b) => Some(b),
            Err(e) if e.is_not_found() => None,
            Err(e) => return Err(e),
        };
        let new = change(current.as_deref())?;
        if swap(path, current.as_deref(), &new)? {
            return Ok(new);
        }
    }
    Err(Error::Failed(format!("{path} kept changing; gave up after {UPDATE_TRIES} tries")))
}

/// [`update`] for a JSON file: `change` gets the parsed value (`None` when
/// the file doesn't exist yet) and returns the value to save.
pub fn update_json<T: serde::Serialize + serde::de::DeserializeOwned>(
    path: &str,
    mut change: impl FnMut(Option<T>) -> Result<T>,
) -> Result<T> {
    let bytes = update(path, |old| {
        let value = match old {
            Some(b) => Some(serde_json::from_slice(b)?),
            None => None,
        };
        Ok(serde_json::to_vec(&change(value)?)?)
    })?;
    Ok(serde_json::from_slice(&bytes)?)
}
