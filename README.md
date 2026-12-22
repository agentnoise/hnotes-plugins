# hnotes plugins

The plugin store for hnotes, a self-hosted markdown notes app. Every plugin here is built from the source in this repository, checked, reviewed by a person, and published in a signed index that hnotes reads in Settings → Plugins → Store.

Plugins run in hnotes' sandbox whatever their source: a plugin can only do what its permissions allow, and its pages can't reach the network. The store adds two things on top: someone has read the code, and the file you install is exactly the one built from that code.

## Submitting a plugin

Open a pull request that adds `plugins/<id>/`, where `<id>` is the plugin's manifest id:

```
plugins/<id>/
  manifest.json      the plugin manifest (see plugin_guide.md)
  store.json         store details, below
  README.md          the plugin's store page: what it does, how to set it up, why it needs each permission
  LICENSE            recommended
  server/            the Rust crate for its server part
    Cargo.toml       [lib] crate-type = ["cdylib"]; hnotes-plugin = { path = "../../../sdk" }
    Cargo.lock       required: builds use --locked
    src/
  views/             HTML views the manifest declares, committed as they are served
  tests/             optional
```

`store.json`:

```json
{
  "author": "Your name",
  "category": "making",
  "min_host": "0.60.0",
  "homepage": "https://example.com/my-plugin"
}
```

- `category`: one of `capture`, `reading`, `making`, `tasks`, `calendar`, `ai`, `views`, `integrations`, `other`.
- `min_host`: the oldest hnotes it runs on. The check works out the lowest it can be from what the plugin uses (0.54.0 for host interface 1, 0.57.0 for `file_swap`, 0.58.0 for `file_read_range`/`file_stat`, 0.60.0 for file viewers).
- `homepage` (optional) must be an `https://` link; `icon` is optional.

Rules the check enforces:

- The folder name is the manifest id, and the version looks like `1.2.3`.
- Any change to a published plugin raises its version. A published version never changes.
- Dependencies come from crates.io (the only local path allowed is the SDK in `sdk/`). No build scripts (`build.rs`), no non-empty `[workspace]`.
- Views are committed files: there is no build step for them. If yours are generated (from TypeScript, say), commit the output and its source in `views/`.
- No other files at the top of the folder; the folder stays under 5 MiB and the zip under 32 MiB.

Writing a plugin is covered by the [plugin guide](plugin_guide.md) and the SDK in `sdk/`. Server parts are written in Rust for now, as that's what the build supports.

### Check it before you open the pull request

You need Python 3.11+, the Rust toolchain from `rust-toolchain.toml` (rustup installs it on first use) and, for the install check, the hnotes container image or an hnotes build:

```sh
python3 tools/registry.py validate plugins/<id>
python3 tools/registry.py build plugins/<id> --out dist
podman run --rm -v "$PWD/dist:/dist:ro" ghcr.io/agentnoise/hnotes-backend:latest \
  hnotes-backend check-plugin /dist/<id>-<version>.zip
```

`check-plugin` installs the zip exactly as hnotes does and lists the host functions the plugin calls next to the permissions it asks for. Install the zip in your own hnotes (Settings → Plugins → Install plugin) to try it.

## What happens to a pull request

1. **Checks** (`.github/workflows/check.yml`), with no secrets and a read-only token: the registry rules, a build from source, hnotes' install check, and a report in the run's summary (permissions, host functions used, warnings, the zip's sha256). The built zip is attached to the run. A pull request that changes no plugin, SDK or tool has nothing to build and passes straight away.
2. **Review** by a maintainer, following [REVIEWING.md](REVIEWING.md). Merging needs their approval.
3. **Publish** (`.github/workflows/publish.yml`) after the merge: every plugin version not yet in the index is built again (the same bytes), attached to a GitHub release `<id>-v<version>`, added to `registry.json`, which is signed and deployed to GitHub Pages.

The build is reproducible: building the same source gives the same zip, byte for byte, on any machine. Anyone can rebuild a plugin and compare its sha256 with the index. The files in the zip are stored uncompressed, because compressed bytes depend on the zlib version.

The first five versions (calendar 1.0.0, cutlist 1.0.0, feeds 1.0.0, model-viewer 1.2.0, moonraker-sync 3.0.0) were published compressed, so a rebuild of those has a different sha256: compare the files inside the zip instead.

## How hnotes uses the index

hnotes fetches `https://agentnoise.github.io/hnotes-plugins/registry.json` and `registry.json.sig`, and verifies the signature against the public key it trusts (`registry_public_key` in its config; the key is in [registry-public-key.txt](registry-public-key.txt)). An index that fails the check lists nothing. When you install a plugin, hnotes downloads its zip, checks its sha256 against the signed index and its `min_host` against its own version, then installs it like any other plugin.

## Maintainers

`plugin_guide.md` and `sdk/` are copies: their main copies live with hnotes, because they change with its plugin interface. Fixes are welcome here as pull requests, and a maintainer carries them over.

`tools/registry.py` does everything the workflows do; run it with `-h` for the commands.

One-time setup of the GitHub repository:

1. Create the signing key on a trusted machine and keep a backup offline:
   `openssl genpkey -algorithm ed25519 -out registry-key.pem`
2. Commit the public key: `python3 tools/registry.py public-key --key registry-key.pem > registry-public-key.txt`. Give the same value to hnotes as its default `registry_public_key`.
3. Create an environment named `registry` (Settings → Environments). Add the private key (the whole PEM file) as its secret `REGISTRY_SIGNING_KEY`, and limit it to the `main` branch. Optionally require a reviewer, so each publish waits for an approval.
4. Settings → Pages: source "GitHub Actions".
5. Protect `main`: pull requests only, the "Check submission" check must pass, at least one approval, and approval from code owners ([.github/CODEOWNERS](.github/CODEOWNERS)).

Removing or pulling a published version isn't automated yet: edit `registry.json` by hand, sign it with the key, and deploy it.
