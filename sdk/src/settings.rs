//! Your plugin's settings for the workspace of this call: manifest defaults,
//! then what the workspace saved, then secrets. No permission needed.
//!
//! Every value is a string (as the settings form saves it): `"true"`,
//! `"42"`, and for a `list` setting a JSON array whose items carry their
//! secret fields too.

use crate::{abi, Result};
use std::cell::OnceCell;
use std::collections::BTreeMap;

thread_local! {
    static CACHE: OnceCell<BTreeMap<String, String>> = const { OnceCell::new() };
}

/// All settings. Read once per call and cached.
pub fn all() -> Result<BTreeMap<String, String>> {
    if let Some(v) = CACHE.with(|c| c.get().cloned()) {
        return Ok(v);
    }
    // SAFETY: host call without arguments.
    let bytes = abi::call(|| unsafe { abi::settings() })?;
    let map: BTreeMap<String, String> = if bytes.is_empty() { BTreeMap::new() } else { serde_json::from_slice(&bytes)? };
    CACHE.with(|c| {
        let _ = c.set(map.clone());
    });
    Ok(map)
}

/// One setting; `None` when it's unset (or empty) or settings can't be read.
pub fn get(key: &str) -> Option<String> {
    all().ok()?.get(key).filter(|v| !v.is_empty()).cloned()
}

/// A `boolean` setting.
pub fn bool(key: &str) -> Option<bool> {
    get(key).map(|v| v == "true")
}

/// A `number` setting (any JSON number, integer or not); `None` when unset
/// or not a number.
pub fn number(key: &str) -> Option<f64> {
    get(key)?.trim().parse().ok()
}

/// A `list` setting's items (empty when unset). Each item has an `id` and
/// your `fields`, secret ones included.
pub fn list<T: serde::de::DeserializeOwned>(key: &str) -> Result<Vec<T>> {
    match get(key) {
        Some(raw) if !raw.trim().is_empty() => Ok(serde_json::from_str(&raw)?),
        _ => Ok(Vec::new()),
    }
}
