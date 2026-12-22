//! hnotes databases (`.hnotesdb`). `path` is workspace-relative, with or
//! without `.hnotesdb`.
//!
//! | To | Permission |
//! |---|---|
//! | [`schema`], [`exists`] | `read_databases` or `write_databases` |
//! | [`query`] | `read_databases` |
//! | [`create`], [`insert`], [`update`] | `write_databases` |
//!
//! Rows are `{ "id": "...", "fields": { "<column id>": value } }`. Cells
//! are keyed by **column id**, not name.

use crate::{abi, Result, Value};

/// The database's schema: `{ "name", "columns": [{ "id", "name", "type",
/// "options" }], … }`, or `None` if there is no database at `path`.
pub fn schema(path: &str) -> Result<Option<Value>> {
    // SAFETY: pointers to live, correctly sized buffers.
    match abi::call(|| unsafe { abi::db_schema(path.as_ptr(), path.len() as i32) }) {
        Ok(b) => Ok(Some(serde_json::from_slice(&b)?)),
        Err(e) if e.is_not_found() => Ok(None),
        Err(e) => Err(e),
    }
}

/// Whether there is a database at `path`.
pub fn exists(path: &str) -> Result<bool> {
    schema(path).map(|s| s.is_some())
}

/// Run one `SELECT` on a database. The table is `data`; write a column by
/// its name in square brackets or by its id
/// (`SELECT [File], [Status] FROM data WHERE [Status] = 'Failed'`).
/// Returns `{ "columns": [...], "rows": [[...]], … }`, at most 500 rows.
pub fn query(path: &str, sql: &str) -> Result<Value> {
    // SAFETY: pointers to live, correctly sized buffers.
    let out = abi::call(|| unsafe { abi::db_query(path.as_ptr(), path.len() as i32, sql.as_ptr(), sql.len() as i32) })?;
    Ok(serde_json::from_slice(&out)?)
}

/// Create a database exactly at `path` (an error if one is there):
/// `schema` is `{ "name": "Print History", "columns": [{ "id": "col_file",
/// "name": "File", "type": "text" }, { "id": "col_status", "name": "Status",
/// "type": "select", "options": ["Success", "Failed"] }] }`. Column types:
/// `text`, `number`, `select`, `multi_select`, `date`, `checkbox`, `url`, `note_link`.
pub fn create(path: &str, schema: &Value) -> Result<()> {
    let s = schema.to_string();
    // SAFETY: pointers to live, correctly sized buffers.
    abi::call(|| unsafe { abi::db_create(path.as_ptr(), path.len() as i32, s.as_ptr(), s.len() as i32) }).map(drop)
}

/// Add a row; `fields` maps column ids to values (missing cells get their
/// defaults). Returns the new row (with its `id`).
pub fn insert(path: &str, fields: &Value) -> Result<Value> {
    let f = fields.to_string();
    // SAFETY: pointers to live, correctly sized buffers.
    let out = abi::call(|| unsafe { abi::db_insert(path.as_ptr(), path.len() as i32, f.as_ptr(), f.len() as i32) })?;
    Ok(serde_json::from_slice(&out)?)
}

/// Change some cells of a row. Returns the row.
pub fn update(path: &str, row_id: &str, fields: &Value) -> Result<Value> {
    let f = fields.to_string();
    // SAFETY: pointers to live, correctly sized buffers.
    let out = abi::call(|| unsafe {
        abi::db_update(
            path.as_ptr(),
            path.len() as i32,
            row_id.as_ptr(),
            row_id.len() as i32,
            f.as_ptr(),
            f.len() as i32,
        )
    })?;
    Ok(serde_json::from_slice(&out)?)
}
