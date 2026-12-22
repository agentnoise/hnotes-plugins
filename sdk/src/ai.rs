//! The person's AI provider, as set up in hnotes (the `use_ai` permission).
//! Your plugin never sees a key or which provider it is.

use crate::{abi, Result};

/// Complete `prompt` with the configured model. Fails when AI isn't set up.
/// Not available to scheduled calls or events.
pub fn complete(prompt: &str) -> Result<String> {
    // SAFETY: pointers to live, correctly sized buffers.
    let out = abi::call(|| unsafe { abi::ai_complete(prompt.as_ptr(), prompt.len() as i32) })?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}
