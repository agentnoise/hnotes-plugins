//! 3D model viewer: the server part.
//!
//! The `model` code block is a view (an iframe). It can't fetch anything, so
//! it asks this plugin for the model file's bytes through the `file`
//! endpoint, in base64 chunks small enough for a view call's 256 KB limit.
//! The view parses STL / 3MF itself (see README for why).
//!
//! The `insert` endpoint answers the "Insert 3D model" slash command.

use hnotes_plugin::ui::{CommandReply, UiRequest};
use hnotes_plugin::{files, json, Error, Request, Response, Result, Value};
use serde::Deserialize;

hnotes_plugin::entry!(handle);

/// Raw bytes per chunk. The 256 KB view-call limit covers only what a view
/// sends; a reply may be up to the 32 MiB response limit. What bounds a
/// chunk is the plugin's work budget (fuel): base64-encoding and quoting
/// 12 MiB in one call ran out of it; 4 MiB chunks load a 50 MB STL fine.
pub const CHUNK: usize = 4 * 1024 * 1024;

/// The largest model this viewer loads. Chunks are read with
/// `files::read_range`, so hnotes' 32 MiB single-read limit doesn't apply;
/// this keeps the browser's copy and GPU buffers sensible.
pub const MAX_FILE: u64 = 128 * 1024 * 1024;

/// Bytes read from the start of the file to tell STL from 3MF.
pub const HEAD: usize = 512;

const PLACEHOLDER: &str = "path/to/model.stl";

fn handle(req: Request) -> Result<Response> {
    match req.ui() {
        Some(Ok(UiRequest::Slash(cmd))) | Some(Ok(UiRequest::Command(cmd))) => {
            let candidates = if looks_like_model_path(&cmd.selection).is_some() {
                Vec::new()
            } else {
                // Offer a model next to the note, if there is one. Listing
                // failing (no files, no note) just means the placeholder.
                files::list(&note_folder(cmd.note_path.as_deref())).unwrap_or_default()
            };
            let block = insert_block(&cmd.selection, cmd.note_path.as_deref(), &candidates);
            Ok(CommandReply::new().insert(block).into())
        }
        Some(Ok(UiRequest::View(v))) => {
            let call: FileCall = serde_json::from_value(v.data)
                .map_err(|e| Error::new(format!("bad request from the view: {e}")))?;
            serve_chunk(&call, v.note_path.as_deref())
        }
        Some(Ok(UiRequest::Fence(_))) => Err("the model block is drawn by its view".into()),
        Some(Err(e)) => Err(e),
        None => Err("this endpoint is for the hnotes app".into()),
    }
}

/// What the view sends: the block's path line and where to read from.
#[derive(Debug, Deserialize)]
pub struct FileCall {
    pub path: String,
    #[serde(default)]
    pub offset: u64,
}

fn serve_chunk(call: &FileCall, note_path: Option<&str>) -> Result<Response> {
    let path = resolve_path(&call.path, note_path).map_err(Error::new)?;
    let st = files::stat(&path).map_err(|e| read_error(e, &path))?;
    if st.is_dir {
        return Err(Error::new(format!("{path} is a folder, not a model")));
    }
    let head = files::read_range(&path, 0, HEAD).map_err(|e| read_error(e, &path))?;
    let (kind, len) = plan_chunk(&path, st.size, &head, call.offset).map_err(Error::new)?;
    let data = files::read_range(&path, call.offset, len).map_err(|e| read_error(e, &path))?;
    Ok(chunk_reply(&path, st.size, kind, &fingerprint(st.size, st.modified_ms), call.offset, &data).into())
}

/// Check a chunk request against the file (its size and first bytes):
/// the model's kind and how many bytes to read from `offset`.
pub fn plan_chunk(path: &str, size: u64, head: &[u8], offset: u64) -> std::result::Result<(&'static str, usize), String> {
    if size > MAX_FILE {
        return Err(format!("{path} is too large ({}); the limit is 128 MiB", human_size(size)));
    }
    let kind = sniff(head, size).ok_or_else(|| format!("{path} is not an STL or 3MF model (its content doesn't look like one)"))?;
    if offset > size {
        return Err(format!("offset {offset} is past the end of {path}"));
    }
    Ok((kind, (size - offset).min(CHUNK as u64) as usize))
}

/// The reply for one chunk: the file's facts (so the view can check the
/// file didn't change between chunks) and the chunk's bytes from `offset`.
pub fn chunk_reply(path: &str, size: u64, kind: &str, fingerprint: &str, offset: u64, data: &[u8]) -> Value {
    json!({
        "path": path,
        "size": size,
        "kind": kind,
        "fingerprint": fingerprint,
        "offset": offset,
        "length": data.len(),
        "data": b64_encode(data),
    })
}

/// Turn a failed read into a message for the block.
pub fn read_error(e: Error, path: &str) -> Error {
    let msg = match &e {
        Error::NotFound(_) => format!("File not found: {path}"),
        Error::PermissionDenied(m) => format!("Not allowed to read {path}: {m}"),
        Error::TooLarge(_) => format!("{path} is too large; the limit is 128 MiB"),
        Error::Invalid(m) => format!("Can't read {path}: {m}"),
        Error::Limit(m) => format!("Too many reads at once, try again ({m})"),
        _ => format!("Couldn't read {path}: {}", e.message()),
    };
    Error::with_status(e.status(), msg)
}

/// Resolve the block's path line to a workspace path.
///
/// - `Projects/Lamp/base.stl` (or `/Projects/…`): from the workspace root.
/// - `./base.stl`, `../parts/x.3mf`: from the note's folder.
///
/// Backslashes count as `/`. The file must end in `.stl` or `.3mf`.
pub fn resolve_path(raw: &str, note_path: Option<&str>) -> std::result::Result<String, String> {
    let raw = raw.trim().replace('\\', "/");
    if raw.is_empty() {
        return Err("No file given: put a workspace path on the block's first line".into());
    }
    if raw.contains('\0') || raw.contains("://") {
        return Err(format!("Not a workspace path: {raw}"));
    }
    let relative = raw.starts_with("./") || raw.starts_with("../");
    // A bare file name (`base.stl`) means the file beside the note; write
    // `/base.stl` for one at the top of the workspace.
    let beside_note = !raw.contains('/') && note_path.is_some();
    let folder = if relative {
        note_folder(Some(note_path.ok_or("A relative path (./ or ../) needs the block to be in a saved note")?))
    } else if beside_note {
        note_folder(note_path)
    } else {
        String::new()
    };
    let mut parts: Vec<&str> = folder.split('/').filter(|s| !s.is_empty()).collect();
    for seg in raw.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(format!("{raw} goes above the workspace folder"));
                }
            }
            s if s.starts_with('.') => return Err(format!("{raw} is in a hidden folder, which plugins can't read")),
            s => parts.push(s),
        }
    }
    let path = parts.join("/");
    if path.is_empty() {
        return Err(format!("Not a file: {raw}"));
    }
    if model_ext(&path).is_none() {
        return Err(format!("{path} is not a model: the viewer shows .stl and .3mf files"));
    }
    Ok(path)
}

/// `"stl"` or `"3mf"` from the file name.
pub fn model_ext(path: &str) -> Option<&'static str> {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".stl") {
        Some("stl")
    } else if lower.ends_with(".3mf") {
        Some("3mf")
    } else {
        None
    }
}

/// What the bytes are: `3mf` (a zip), `stl-binary` or `stl-ascii`.
pub fn sniff(head: &[u8], size: u64) -> Option<&'static str> {
    if head.starts_with(b"PK\x03\x04") {
        return Some("3mf");
    }
    if head.len() >= 84 {
        let n = u32::from_le_bytes([head[80], head[81], head[82], head[83]]) as u64;
        if 84 + 50 * n == size {
            return Some("stl-binary");
        }
    }
    let start = head.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(head.len());
    let word = &head[start..head.len().min(start + 5)];
    if word.eq_ignore_ascii_case(b"solid") {
        return Some("stl-ascii");
    }
    // A binary STL whose triangle count is off (some exporters) still has
    // 50-byte records after the header.
    if size > 84 && (size - 84).is_multiple_of(50) {
        return Some("stl-binary");
    }
    None
}

/// What the view compares between chunk calls to notice the file changing
/// under it: its size and last-change time.
pub fn fingerprint(size: u64, modified_ms: i64) -> String {
    format!("{size:x}-{modified_ms:x}")
}

/// Standard base64 with padding (what the view's `atob` reads).
pub fn b64_encode(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

fn human_size(n: u64) -> String {
    format!("{:.1} MB", n as f64 / 1_048_576.0)
}

/// The folder of a note (`""` at the root, or with no note).
pub fn note_folder(note_path: Option<&str>) -> String {
    match note_path.and_then(|p| p.rsplit_once('/')) {
        Some((dir, _)) => dir.to_string(),
        None => String::new(),
    }
}

/// The selection, if it's a single line naming an .stl/.3mf file.
pub fn looks_like_model_path(selection: &str) -> Option<String> {
    let s = selection.trim().trim_matches(|c| c == '`' || c == '"' || c == '\'').trim();
    if s.is_empty() || s.contains('\n') || s.len() > 512 {
        return None;
    }
    model_ext(s).map(|_| s.to_string())
}

/// The Markdown the slash command inserts: the selection if it's a model
/// path, else a model in the note's folder (closest first), else a
/// placeholder.
pub fn insert_block(selection: &str, note_path: Option<&str>, candidates: &[String]) -> String {
    let path = looks_like_model_path(selection).unwrap_or_else(|| {
        let folder = note_folder(note_path);
        let depth = |p: &str| p.matches('/').count();
        candidates
            .iter()
            .filter(|p| model_ext(p).is_some())
            .filter(|p| !p.split('/').any(|s| s.starts_with('.')))
            .filter(|p| folder.is_empty() || p.starts_with(&format!("{folder}/")))
            .min_by_key(|p| (depth(p), p.to_ascii_lowercase()))
            .cloned()
            .unwrap_or_else(|| PLACEHOLDER.to_string())
    });
    format!("\n```model\n{path}\n```\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64_decode(s: &str) -> Option<Vec<u8>> {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let (mut out, mut acc, mut bits) = (Vec::new(), 0u32, 0);
        for c in s.bytes().take_while(|&c| c != b'=') {
            acc = acc << 6 | T.iter().position(|&t| t == c)? as u32;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
        Some(out)
    }

    #[test]
    fn base64() {
        for (a, b) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(b64_encode(a.as_bytes()), b);
            assert_eq!(b64_decode(b).unwrap(), a.as_bytes());
        }
    }

    fn binary_stl(tris: u32) -> Vec<u8> {
        let mut v = vec![0u8; 80];
        v.extend_from_slice(&tris.to_le_bytes());
        v.extend(std::iter::repeat_n(0u8, 50 * tris as usize));
        v
    }

    #[test]
    fn absolute_paths() {
        assert_eq!(resolve_path("Projects/Lamp/base.stl", None).unwrap(), "Projects/Lamp/base.stl");
        assert_eq!(resolve_path("  /Projects/Lamp/base.STL \n", Some("x.md")).unwrap(), "Projects/Lamp/base.STL");
        assert_eq!(resolve_path("Projects\\Lamp\\a.3mf", None).unwrap(), "Projects/Lamp/a.3mf");
        assert_eq!(resolve_path("Projects/./Lamp//a.3mf", None).unwrap(), "Projects/Lamp/a.3mf");
        assert_eq!(resolve_path("a/b/../c.stl", None).unwrap(), "a/c.stl");
    }

    #[test]
    fn relative_paths() {
        let note = Some("Projects/Lamp/Notes.md");
        assert_eq!(resolve_path("./base.stl", note).unwrap(), "Projects/Lamp/base.stl");
        assert_eq!(resolve_path("../Shared/x.3mf", note).unwrap(), "Projects/Shared/x.3mf");
        assert_eq!(resolve_path("./base.stl", Some("Root.md")).unwrap(), "base.stl");
        assert!(resolve_path("./base.stl", None).unwrap_err().contains("saved note"));
        assert_eq!(resolve_path("base.stl", note).unwrap(), "Projects/Lamp/base.stl");
        assert_eq!(resolve_path("/base.stl", note).unwrap(), "base.stl");
        assert_eq!(resolve_path("base.stl", None).unwrap(), "base.stl");
        assert!(resolve_path("../../../x.stl", note).unwrap_err().contains("above"));
    }

    #[test]
    fn bad_paths() {
        assert!(resolve_path("", None).unwrap_err().contains("No file"));
        assert!(resolve_path("Projects/notes.md", None).unwrap_err().contains("not a model"));
        assert!(resolve_path(".hnotes/x.stl", None).unwrap_err().contains("hidden"));
        assert!(resolve_path("https://example.com/a.stl", None).unwrap_err().contains("Not a workspace"));
        assert!(resolve_path("..", None).is_err());
    }

    #[test]
    fn sniffs_models() {
        let two = binary_stl(2);
        assert_eq!(sniff(&two, two.len() as u64), Some("stl-binary"));
        // A binary STL whose header starts with "solid" is still binary.
        let mut b = binary_stl(1);
        b[..5].copy_from_slice(b"solid");
        assert_eq!(sniff(&b, b.len() as u64), Some("stl-binary"));
        assert_eq!(sniff(b"  solid cube\nfacet normal 0 0 1\n", b"  solid cube\nfacet normal 0 0 1\n".len() as u64), Some("stl-ascii"));
        assert_eq!(sniff(b"PK\x03\x04rest", b"PK\x03\x04rest".len() as u64), Some("3mf"));
        assert_eq!(sniff(b"hello", b"hello".len() as u64), None);
        assert_eq!(sniff(b"", b"".len() as u64), None);
        let mut wrong_count = binary_stl(3);
        wrong_count[80] = 9;
        assert_eq!(sniff(&wrong_count, wrong_count.len() as u64), Some("stl-binary"));
    }

    /// Serve `bytes` the way serve_chunk does, from its size and head.
    fn chunk(bytes: &[u8], offset: u64) -> std::result::Result<Value, String> {
        let size = bytes.len() as u64;
        let (kind, len) = plan_chunk("m.stl", size, &bytes[..bytes.len().min(HEAD)], offset)?;
        let data = &bytes[offset as usize..offset as usize + len];
        Ok(chunk_reply("m.stl", size, kind, &fingerprint(size, 7), offset, data))
    }

    #[test]
    fn chunks_cover_the_file() {
        let mut bytes = binary_stl(200_000); // 10,000,084 bytes: three chunks
        for (i, b) in bytes.iter_mut().enumerate().skip(84) {
            *b = (i % 251) as u8;
        }
        let mut got = Vec::new();
        let mut offset = 0u64;
        loop {
            let v = chunk(&bytes, offset).unwrap();
            assert_eq!(v["size"], bytes.len());
            assert_eq!(v["kind"], "stl-binary");
            assert!(v.to_string().len() < 32 * 1024 * 1024, "reply must fit hnotes' response limit");
            got.extend(b64_decode(v["data"].as_str().unwrap()).unwrap());
            assert_eq!(got.len() as u64, offset + v["length"].as_u64().unwrap());
            offset = got.len() as u64;
            if offset == bytes.len() as u64 {
                break;
            }
        }
        assert_eq!(got, bytes);
        // At the end: an empty chunk, not an error.
        assert_eq!(chunk(&bytes, bytes.len() as u64).unwrap()["length"], 0);
        assert!(chunk(&bytes, bytes.len() as u64 + 1).is_err());
    }

    #[test]
    fn chunk_errors() {
        assert!(plan_chunk("a.stl", 18, b"not a model at all", 0).unwrap_err().contains("not an STL or 3MF"));
        // Only the size decides "too large"; the file is never read whole.
        assert!(plan_chunk("a.stl", MAX_FILE + 1, b"solid x", 0).unwrap_err().contains("too large"));
        assert_eq!(plan_chunk("a.stl", MAX_FILE, b"solid x", 0).unwrap(), ("stl-ascii", CHUNK));
    }

    #[test]
    fn fingerprint_follows_size_and_change_time() {
        assert_eq!(fingerprint(100, 5), fingerprint(100, 5));
        assert_ne!(fingerprint(100, 5), fingerprint(100, 6));
        assert_ne!(fingerprint(100, 5), fingerprint(101, 5));
    }

    #[test]
    fn read_errors_are_clear() {
        let e = read_error(Error::NotFound("x".into()), "a.stl");
        assert_eq!((e.status(), e.message()), (404, "File not found: a.stl"));
        let e = read_error(Error::PermissionDenied("needs the 'read_files' permission".into()), "a.stl");
        assert_eq!(e.status(), 403);
        assert!(e.message().contains("read_files"));
        let e = read_error(Error::TooLarge("x".into()), "a.stl");
        assert_eq!(e.status(), 413);
        assert!(e.message().contains("128 MiB"));
    }

    #[test]
    fn slash_command_block() {
        assert_eq!(insert_block("Projects/a.stl", None, &[]), "\n```model\nProjects/a.stl\n```\n");
        assert_eq!(insert_block("`./b.3mf`", None, &[]), "\n```model\n./b.3mf\n```\n");
        assert_eq!(insert_block("hello world", None, &[]), "\n```model\npath/to/model.stl\n```\n");
        let files: Vec<String> = ["P/L/sub/deep.stl", "P/L/Notes.md", "P/L/b.3MF", "P/L/a.stl", "Other/x.stl", "P/L/.cache/y.stl"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(insert_block("", Some("P/L/Notes.md"), &files), "\n```model\nP/L/a.stl\n```\n");
        assert_eq!(insert_block("", Some("Q/Notes.md"), &files), "\n```model\npath/to/model.stl\n```\n");
        assert_eq!(note_folder(Some("Root.md")), "");
        assert_eq!(note_folder(None), "");
    }
}
