# 3D model viewer (hnotes plugin `model-viewer`)

Shows STL and 3MF files from your workspace in 3D. You can turn them, zoom and pan, and the bar shows the triangle count and the model's size in millimetres.

- **From the file tree:** while the plugin is enabled in the workspace, `.stl` and `.3mf` files appear in the file tree. Click one to open it as a page, like a PDF (manifest `client.viewers`; the URL is `/files/<path>`).
- **In a note:** a `model` code block with the file's path:

````markdown
```model
Projects/Lamp/base.stl
```
````

## Using it

- **Turn:** drag.
- **Pan:** right-drag, middle-drag or Shift-drag. On touch, drag with two fingers.
- **Zoom:** pinch, or the mouse wheel. The wheel only zooms after you've clicked the model, so scrolling the note past the block still scrolls. A hint appears if you wheel before clicking. On a file's page the wheel zooms straight away.
- **Reset:** the Reset button, or double-click the model. Reset fits the whole model in view.

Lighting is two-sided, so STL files with flipped triangles still look solid. Each triangle is shaded flat, as slicers and CAD previews do.

### Slash command

**Insert 3D model** (`/`) inserts a `model` block. It fills in the path from the first match below:

1. The selection, if it's a single line ending in `.stl` or `.3mf`. hnotes inserts after the selection and never replaces it, so the selected text stays where it was.
2. The model closest to the note: the first `.stl`/`.3mf` in the note's folder, then in its subfolders.
3. Otherwise, the placeholder `path/to/model.stl`.

## Block format

The first non-empty line is the file. Option lines can follow it:

````markdown
```model
./parts/bracket.3mf
color: #4a90d9
height: 480
up: y
```
````

| Line | Meaning |
|---|---|
| path | A bare name (`file.stl`) is the file beside the note. `Folder/file.stl` is relative to the workspace root, as is `/file.stl`. `./file.stl` and `../other/file.3mf` are relative to the note's folder. The file must end in `.stl` or `.3mf`. Hidden folders (`.hnotes`, `.git`…) can't be read. |
| `color: #rrggbb` | The model's colour (`#rgb` works too). Default: a neutral blue-grey. |
| `height: 360` | The 3D area's height in pixels, from 150 to 1200. Default: 360. |
| `up: z` / `up: y` | Which axis points up. STL and 3MF use Z (the default). Use `y` for files exported from Y-up tools. |

A line it doesn't understand appears as a warning under the model. The model is still shown.

Supported formats:

- **STL:** binary and ASCII. A binary file whose header begins with `solid` is still read as binary.
- **3MF:** the core spec. This covers several objects, components, build-item and component transforms, the `unit` attribute (micron to metre, converted to mm), and the production extension's `p:path` components (other model parts in the zip, the way Bambu Studio and OrcaSlicer save projects). Objects of type `other` and build items with `printable="0"` are left out. Colours, materials and textures are ignored.

## Errors shown in the block

| Problem | Message |
|---|---|
| The file doesn't exist | File not found: … |
| Not a `.stl`/`.3mf` name | … is not a model: the viewer shows .stl and .3mf files |
| The content isn't STL or 3MF | … is not an STL or 3MF model |
| The file is over 128 MiB | … is too large; the limit is 128 MiB |
| More than 5,000,000 triangles | The model has N triangles; the viewer shows at most 5,000,000 |
| A damaged 3MF (bad zip, bad compressed data, triangle pointing past the vertex list, missing object) | A message saying which |
| The `read_files` permission is missing | Not allowed to read …: needs the 'read_files' permission |
| No WebGL, or the graphics card runs out of memory | A message saying so |
| A path above the workspace, or in a hidden folder | A message saying so |

## Limits

- **Needs hnotes 0.58 or later** (version 1.1 reads files in ranges; 1.0 works on older hnotes, up to 32 MiB).
- **Files up to 128 MiB.** Each chunk is read with `files::read_range`, so only the chunk's bytes (plus the first 512, to recognise the format) are read per call, and hnotes' 32 MiB single-read limit doesn't apply.
- **Up to 5,000,000 triangles.** The GPU needs about 48 bytes per triangle. A binary STL at the 128 MiB cap holds about 2,700,000 triangles, so the triangle limit only applies to 3MF and ASCII files.
- **Load time.** The file comes over in 4 MiB chunks, up to four calls at a time, so a 30 MB STL takes eight calls. Bigger chunks would fit hnotes' 32 MiB answer limit, but base64-encoding 12 MiB in one call runs out of the plugin's work budget (fuel).
- **The file changing mid-load.** Each chunk carries a fingerprint: the file's size and last-change time (`files::stat`). If the file changes while loading, the view starts over once, then gives up with a message.

## Why the view parses, not the server

The server part only checks the path, recognises the format from the first bytes, and sends the raw bytes in chunks. The JavaScript in the view parses them. The reasons:

- **Every view call is a fresh WASM instance with no memory.** If the server parsed, it would have to re-parse the whole model for every chunk, or cache the result in plugin storage, which needs the `plugin_storage` permission.
- **Fuel.** A 30 MB 3MF can hold 150 MB or more of XML. Inflating and scanning that inside the 1,000,000,000-fuel budget, in 256 MiB of memory, is not safe. In the browser it takes about 0.5 s for 600,000 triangles (43 MB of XML).
- **Smaller transfers for 3MF.** The compressed zip is smaller than the mesh it holds, so sending the zip moves fewer bytes. For binary STL the raw file is only about 40% larger than a float mesh, so the difference is small.
- **A tiny server part** (about 140 KB of WASM) that needs only `read_files`.

The view unzips 3MF with the browser's `DecompressionStream('deflate-raw')`. If that's missing it uses a small built-in inflater, which is tested against zlib.

## Rendering

Minimal hand-written WebGL 1, with no three.js:

- one draw call;
- positions are centred on the model for float precision;
- one flat normal per triangle, stored as 4 bytes;
- a key light, a fill light and hemisphere ambient, in view space, so the shape reads from any angle.

The view is a single 39 KB HTML file. three.js would add about 600 KB minified and do nothing this viewer needs.

The view follows the app's theme. It sets the `theme` properties from `init` on `:root` and uses `--color-text-primary`, `--color-text-secondary`, `--color-border-primary`, `--color-danger`, `--color-warning`, `--font-sans` and `--font-mono`. The 3D canvas is transparent. For the background, the view uses the first theme property named like `--color-bg…`/`--color-background…`, since the guide doesn't name one.

## Permissions

- **`read_files`**: read the model file, and list the note's folder for the slash command's suggestion.

That's all. The plugin writes nothing and keeps no state.

## Layout

```
manifest.json
server/            Rust crate (the WASM server part)
views/src/         the view's sources: model.html (template), parse.js, viewer.js
views/model.html   the built single-file view (both scripts inlined)
tests/parse.test.js  Node tests for parse.js
views/src/build_view.py  inlines the scripts into views/model.html
tests/samples/     cube.stl (binary, 20 mm), parts.3mf (cube + tetrahedron via p:path); make_samples.py writes them
```

## Building

Run these from the repository's top folder. You need Python 3.11+ and Rust (rustup installs the pinned toolchain on first use).

```sh
(cd plugins/model-viewer/server && cargo test)   # unit tests
python3 tools/registry.py build plugins/model-viewer --out dist
```

After changing anything in `views/src/`, rebuild the view and commit it: `python3 plugins/model-viewer/views/src/build_view.py`. There's no npm step; Node 18 or later is only needed for the tests.

Checks, from `plugins/model-viewer/`:

```sh
cd server
cargo test
cargo clippy --all-targets -- -D warnings
cargo clippy --target wasm32-unknown-unknown -- -D warnings
cd .. && node --test tests/parse.test.js
```

To install, go to Settings → Plugins → Install plugin, pick the zip from `dist/`, then click **Enable**. To try it, copy the files in `tests/samples/` into the workspace and point a block at them.
