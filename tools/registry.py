#!/usr/bin/env python3
"""hnotes plugin registry tool. Standard library only, plus the `openssl`
command for Ed25519 (OpenSSL 3 or later).

  registry.py validate [--previous registry.json] [--reports DIR] plugins/<id> ...
      The registry's own rules for a submission (layout, store.json, the
      version bump, min_host). hnotes' install rules are checked by
      `hnotes-backend check-plugin` on the built zip; --reports reads its
      --json output (<id>.json) to check min_host against what the plugin uses.

  registry.py changed [--previous registry.json] [--all]
      Print the plugin folders whose manifest version isn't published yet.

  registry.py build plugins/<id> --out DIR
      Build the WASM from source and pack DIR/<id>-<version>.zip the same way
      every time (byte-for-byte), plus DIR/<id>-<version>.json (its registry
      entry). Prints the zip's sha256.

  registry.py index --previous registry.json --built DIR --download-base URL --out registry.json
      Add the built versions to the index. A published version never changes:
      the same version with a different sha256 is refused.

  registry.py sign registry.json --key key.pem        writes registry.json.sig
  registry.py verify registry.json --public-key KEY    KEY: base64 or a file
  registry.py public-key --key key.pem                 prints the base64 key hnotes trusts
"""

import argparse
import base64
import datetime
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SDK = ROOT / "sdk"
SCHEMA = 1

CATEGORIES = ["capture", "reading", "making", "tasks", "calendar", "ai", "views", "integrations", "other"]
# Top-level entries a plugin folder may hold.
ALLOWED_ENTRIES = {"manifest.json", "store.json", "README.md", "LICENSE", "server", "views", "tests"}
MAX_FOLDER_BYTES = 5 * 1024 * 1024
MAX_ZIP_BYTES = 32 * 1024 * 1024
# What needs which hnotes: the oldest version min_host may name.
BASE_MIN_HOST = "0.54.0"  # host interface 1
HOST_FUNCTION_MIN = {"file_swap": "0.57.0", "file_read_range": "0.58.0", "file_stat": "0.58.0"}
VIEWERS_MIN_HOST = "0.60.0"
ZIP_DATE = (1980, 1, 1, 0, 0, 0)
# A raw Ed25519 public key as DER (SubjectPublicKeyInfo) is this prefix + 32 bytes.
ED25519_SPKI_PREFIX = bytes.fromhex("302a300506032b6570032100")


class Problem(Exception):
    pass


# ---------- helpers ----------

def version_key(v):
    """Dotted numeric version; anything non-numeric counts as 0 (like hnotes)."""
    return tuple(int(p) if p.isdigit() else 0 for p in str(v).strip().split("."))


def is_version(v):
    return isinstance(v, str) and re.fullmatch(r"\d+\.\d+\.\d+", v) is not None


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def read_json(path):
    try:
        return json.loads(Path(path).read_text())
    except (OSError, ValueError) as e:
        raise Problem(f"{path}: {e}")


def load_previous(where):
    """The published index (a file or URL); an empty one if there's none yet."""
    if not where:
        return {"schema": SCHEMA, "plugins": []}
    if re.match(r"https?://", where):
        try:
            with urllib.request.urlopen(where, timeout=30) as r:
                return json.loads(r.read())
        except urllib.error.HTTPError as e:
            if e.code == 404:
                return {"schema": SCHEMA, "plugins": []}
            raise
    if not Path(where).exists():
        return {"schema": SCHEMA, "plugins": []}
    return read_json(where)


def published(previous):
    """{id: {version: sha256}}"""
    return {p["id"]: {v["version"]: v["sha256"] for v in p.get("versions", [])} for p in previous.get("plugins", [])}


def view_paths(manifest):
    client = manifest.get("client") or {}
    views = []
    if client.get("settings_view"):
        views.append(client["settings_view"])
    views += [f["view"] for f in client.get("fences", []) if f.get("view")]
    views += [v["view"] for v in client.get("viewers", []) if v.get("view")]
    return sorted(set(views))


def plugin_dirs(args):
    out = []
    for a in args:
        d = Path(a)
        if not (d / "manifest.json").is_file():
            raise Problem(f"{a} isn't a plugin folder (no manifest.json)")
        out.append(d)
    return out


def folder_size(d):
    return sum(f.stat().st_size for f in d.rglob("*") if f.is_file() and "target" not in f.relative_to(d).parts)


# ---------- validate ----------

def check_cargo(d, errors):
    cargo = d / "server" / "Cargo.toml"
    if not cargo.is_file():
        errors.append("the manifest has a server part but there is no server/Cargo.toml")
        return
    if not (d / "server" / "Cargo.lock").is_file():
        errors.append("server/Cargo.lock is missing (builds use --locked)")
    if (d / "server" / "build.rs").exists():
        errors.append("build scripts (server/build.rs) aren't allowed")
    try:
        toml = tomllib.loads(cargo.read_text())
    except tomllib.TOMLDecodeError as e:
        errors.append(f"server/Cargo.toml: {e}")
        return
    if toml.get("package", {}).get("build"):
        errors.append("build scripts (package.build) aren't allowed")
    if toml.get("workspace"):
        # An empty [workspace] (keeps the crate out of a surrounding one) is fine.
        errors.append("server/Cargo.toml's [workspace] must be empty")
    crate_types = toml.get("lib", {}).get("crate-type", [])
    if "cdylib" not in crate_types:
        errors.append('server/Cargo.toml needs [lib] crate-type = ["cdylib"]')
    sections = [toml.get("dependencies", {}), toml.get("build-dependencies", {})]
    for target in toml.get("target", {}).values():
        sections += [target.get("dependencies", {}), target.get("build-dependencies", {})]
    for deps in sections:
        for name, spec in deps.items():
            if not isinstance(spec, dict):
                continue
            if "git" in spec:
                errors.append(f"dependency {name} comes from git; use crates.io")
            if "path" in spec:
                target = (d / "server" / spec["path"]).resolve()
                if target != SDK.resolve():
                    errors.append(f"dependency {name} is a local path other than the SDK (../../../sdk)")


def min_host_needed(manifest, host_functions):
    need = BASE_MIN_HOST
    for f in host_functions:
        m = HOST_FUNCTION_MIN.get(f)
        if m and version_key(m) > version_key(need):
            need = m
    if (manifest.get("client") or {}).get("viewers") and version_key(VIEWERS_MIN_HOST) > version_key(need):
        need = VIEWERS_MIN_HOST
    return need


def validate_one(d, previous, reports):
    errors = []
    manifest = read_json(d / "manifest.json")
    pid = manifest.get("id", "")
    if d.name != pid:
        errors.append(f"the folder is named {d.name} but the manifest id is {pid!r}")
    version = manifest.get("version", "")
    if not is_version(version):
        errors.append(f"version {version!r} must look like 1.2.3")
    for entry in sorted(p.name for p in d.iterdir()):
        if entry not in ALLOWED_ENTRIES and entry != "target":
            errors.append(f"{entry} isn't allowed in a plugin folder (allowed: {', '.join(sorted(ALLOWED_ENTRIES))})")
    if not (d / "README.md").is_file():
        errors.append("README.md is missing (it's the plugin's store page)")
    if folder_size(d) > MAX_FOLDER_BYTES:
        errors.append(f"the folder is over {MAX_FOLDER_BYTES // 1048576} MiB")
    for v in view_paths(manifest):
        if not (d / v).is_file():
            errors.append(f"the manifest declares {v} but it isn't in the folder (views are committed, not built)")
    if manifest.get("server"):
        check_cargo(d, errors)

    store_path = d / "store.json"
    store = {}
    if not store_path.is_file():
        errors.append("store.json is missing")
    else:
        store = read_json(store_path)
        unknown = set(store) - {"author", "category", "min_host", "homepage", "icon"}
        if unknown:
            errors.append(f"store.json has unknown keys: {', '.join(sorted(unknown))}")
        if not str(store.get("author", "")).strip():
            errors.append("store.json needs an author")
        if store.get("category") not in CATEGORIES:
            errors.append(f"store.json category must be one of: {', '.join(CATEGORIES)}")
        if not is_version(store.get("min_host", "")):
            errors.append("store.json min_host must be an hnotes version like 0.60.0")
        homepage = store.get("homepage")
        if homepage is not None and not re.match(r"https://", str(homepage)):
            errors.append("store.json homepage must be an https:// link")

    versions = previous.get(pid, {})
    if versions and is_version(version):
        latest = max(versions, key=version_key)
        if version in versions:
            errors.append(f"{pid} {version} is already published: raise the version for any change")
        elif version_key(version) <= version_key(latest):
            errors.append(f"version {version} must be higher than the published {latest}")

    report_path = Path(reports) / f"{pid}.json" if reports else None
    if report_path and report_path.is_file() and is_version(store.get("min_host", "")):
        funcs = read_json(report_path).get("host_functions", [])
        need = min_host_needed(manifest, funcs)
        if version_key(store["min_host"]) < version_key(need):
            errors.append(f"min_host {store['min_host']} is too old: what it uses needs hnotes {need}")
    elif is_version(store.get("min_host", "")):
        need = min_host_needed(manifest, [])
        if version_key(store["min_host"]) < version_key(need):
            errors.append(f"min_host {store['min_host']} is too old: it needs hnotes {need}")
    return pid or d.name, errors


def cmd_validate(a):
    previous = published(load_previous(a.previous))
    failed = False
    for d in plugin_dirs(a.plugins):
        pid, errors = validate_one(d, previous, a.reports)
        if errors:
            failed = True
            print(f"{pid}: FAILED")
            for e in errors:
                print(f"  - {e}")
        else:
            print(f"{pid}: ok")
    return 1 if failed else 0


def cmd_changed(a):
    previous = published(load_previous(a.previous))
    for d in sorted((ROOT / "plugins").iterdir()):
        if not (d / "manifest.json").is_file():
            continue
        m = read_json(d / "manifest.json")
        if a.all or m.get("version") not in previous.get(m.get("id"), {}):
            print(d.relative_to(ROOT))
    return 0


# ---------- build ----------

def crate_wasm_name(cargo_toml):
    toml = tomllib.loads(cargo_toml.read_text())
    name = toml.get("lib", {}).get("name") or toml["package"]["name"]
    return name.replace("-", "_") + ".wasm"


# Builds happen in this fixed folder: Cargo hashes a path dependency's
# absolute location (the SDK's) into the build, so the same source built
# from two different checkouts would differ by a few bytes.
STAGE = Path("/tmp/hnotes-registry-build")


def build_wasm(d, target_dir):
    stage = STAGE
    for sub in ("sdk", "plugins"):
        shutil.rmtree(stage / sub, ignore_errors=True)
    (stage / "plugins").mkdir(parents=True, exist_ok=True)
    ignore = shutil.ignore_patterns("target")
    shutil.copytree(SDK, stage / "sdk", ignore=ignore)
    shutil.copytree(d, stage / "plugins" / d.name, ignore=ignore)
    shutil.copy2(ROOT / "rust-toolchain.toml", stage / "rust-toolchain.toml")
    server = stage / "plugins" / d.name / "server"

    env = dict(os.environ)
    # Absolute paths end up in the WASM (panic messages): map them to fixed
    # names. rustc applies the last prefix that matches, so the most specific
    # comes last.
    home = str(Path.home())
    cargo_home = env.get("CARGO_HOME") or str(Path.home() / ".cargo")
    env["RUSTFLAGS"] = " ".join([
        f"--remap-path-prefix={home}=/home",
        f"--remap-path-prefix={cargo_home}=/cargo",
        f"--remap-path-prefix={stage}=/registry",
    ])
    env["CARGO_TARGET_DIR"] = str(target_dir or stage / "target")
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "--target", "wasm32-unknown-unknown"],
        cwd=server, env=env, check=True,
    )
    return Path(env["CARGO_TARGET_DIR"]) / "wasm32-unknown-unknown" / "release" / crate_wasm_name(server / "Cargo.toml")


def write_zip(out, entries):
    """entries: [(name, bytes)]. Same input, same bytes.

    Stored, not compressed: zlib and zlib-ng compress the same input to
    different bytes, so a compressed zip would depend on the machine.
    """
    with zipfile.ZipFile(out, "w") as z:
        for name, data in entries:
            info = zipfile.ZipInfo(name, date_time=ZIP_DATE)
            info.compress_type = zipfile.ZIP_STORED
            info.external_attr = 0o644 << 16
            info.create_system = 3
            z.writestr(info, data)


def cmd_build(a):
    d = plugin_dirs([a.plugin])[0]
    manifest = read_json(d / "manifest.json")
    store = read_json(d / "store.json")
    pid, version = manifest["id"], manifest["version"]
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)

    entries = [("manifest.json", (d / "manifest.json").read_bytes())]
    if manifest.get("server"):
        wasm = build_wasm(d, Path(a.target_dir) if a.target_dir else None)
        entries.append((manifest["server"]["wasm"].strip(), wasm.read_bytes()))
    for v in view_paths(manifest):
        entries.append((v, (d / v).read_bytes()))
    entries.append(("README.md", (d / "README.md").read_bytes()))
    entries = [entries[0]] + sorted(entries[1:])

    zip_name = f"{pid}-{version}.zip"
    zip_path = out / zip_name
    write_zip(zip_path, entries)
    if zip_path.stat().st_size > MAX_ZIP_BYTES:
        raise Problem(f"{zip_name} is over {MAX_ZIP_BYTES // 1048576} MiB")
    digest = sha256(zip_path)
    entry = {
        "id": pid,
        "name": manifest.get("name", pid),
        "description": manifest.get("description", ""),
        "author": store.get("author", ""),
        "category": store.get("category", "other"),
        "icon": store.get("icon"),
        "homepage": store.get("homepage"),
        "permissions": manifest.get("permissions", []),
        "version": version,
        "min_host": store.get("min_host"),
        "file": zip_name,
        "sha256": digest,
    }
    (out / f"{pid}-{version}.json").write_text(json.dumps(entry, indent=2, ensure_ascii=False) + "\n")
    print(f"{zip_name} {digest}")
    return 0


# ---------- index ----------

def cmd_index(a):
    previous = load_previous(a.previous)
    plugins = {p["id"]: p for p in previous.get("plugins", [])}
    base = a.download_base.rstrip("/") + "/"
    added = 0
    for f in sorted(Path(a.built).glob("*.json")):
        e = read_json(f)
        if not {"id", "version", "file", "sha256"} <= set(e):
            continue  # not a build entry (e.g. previous.json)
        pid, version = e["id"], e["version"]
        p = plugins.setdefault(pid, {"id": pid, "versions": []})
        have = {v["version"]: v for v in p.get("versions", [])}
        if version in have:
            if have[version]["sha256"] != e["sha256"]:
                raise Problem(f"{pid} {version} is already published with different contents; raise the version")
            continue
        url = a.url_pattern.format(base=base, id=pid, version=version, file=e["file"])
        p.setdefault("versions", []).append(
            {"version": version, "min_host": e.get("min_host"), "download": url, "sha256": e["sha256"]}
        )
        p["versions"].sort(key=lambda v: version_key(v["version"]), reverse=True)
        newest = p["versions"][0]["version"]
        p["latest"] = newest
        if version == newest:
            for k in ("name", "description", "author", "category", "icon", "homepage", "permissions"):
                if e.get(k) is not None:
                    p[k] = e[k]
        added += 1
    index = {
        "schema": SCHEMA,
        "updated": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "plugins": sorted(plugins.values(), key=lambda p: p["id"]),
    }
    Path(a.out).write_text(json.dumps(index, indent=2, ensure_ascii=False) + "\n")
    print(f"{a.out}: {len(index['plugins'])} plugins, {added} new versions")
    return 0


# ---------- signing ----------

def openssl(*args, input_bytes=None):
    r = subprocess.run(["openssl", *args], input=input_bytes, capture_output=True)
    if r.returncode != 0:
        raise Problem("openssl " + " ".join(args[:2]) + ": " + r.stderr.decode(errors="replace").strip())
    return r.stdout


def cmd_sign(a):
    sig = openssl("pkeyutl", "-sign", "-inkey", a.key, "-rawin", "-in", a.index)
    Path(a.index + ".sig").write_text(base64.b64encode(sig).decode() + "\n")
    print(f"wrote {a.index}.sig")
    return 0


def raw_public_key(key_pem):
    der = openssl("pkey", "-in", key_pem, "-pubout", "-outform", "DER")
    if not der.startswith(ED25519_SPKI_PREFIX) or len(der) != len(ED25519_SPKI_PREFIX) + 32:
        raise Problem("that isn't an Ed25519 key")
    return der[len(ED25519_SPKI_PREFIX):]


def cmd_public_key(a):
    print(base64.b64encode(raw_public_key(a.key)).decode())
    return 0


def cmd_verify(a):
    key = a.public_key
    if Path(key).is_file():
        key = Path(key).read_text()
    raw = base64.b64decode(key.strip())
    sig = base64.b64decode(Path(a.index + ".sig").read_text().strip())
    with tempfile.TemporaryDirectory() as t:
        pub = Path(t) / "pub.der"
        pub.write_bytes(ED25519_SPKI_PREFIX + raw)
        sigf = Path(t) / "sig"
        sigf.write_bytes(sig)
        r = subprocess.run(
            ["openssl", "pkeyutl", "-verify", "-pubin", "-keyform", "DER", "-inkey", str(pub),
             "-rawin", "-in", a.index, "-sigfile", str(sigf)],
            capture_output=True,
        )
    if r.returncode != 0:
        print(f"{a.index}: signature does NOT verify")
        return 1
    print(f"{a.index}: signature verified")
    return 0


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)

    p = sub.add_parser("validate")
    p.add_argument("plugins", nargs="+")
    p.add_argument("--previous")
    p.add_argument("--reports")
    p.set_defaults(fn=cmd_validate)

    p = sub.add_parser("changed")
    p.add_argument("--previous")
    p.add_argument("--all", action="store_true")
    p.set_defaults(fn=cmd_changed)

    p = sub.add_parser("build")
    p.add_argument("plugin")
    p.add_argument("--out", required=True)
    p.add_argument("--target-dir")
    p.set_defaults(fn=cmd_build)

    p = sub.add_parser("index")
    p.add_argument("--previous")
    p.add_argument("--built", required=True)
    p.add_argument("--download-base", required=True)
    p.add_argument("--url-pattern", default="{base}{file}",
                   help="download URL; fields {base} {id} {version} {file} (GitHub releases: {base}{id}-v{version}/{file})")
    p.add_argument("--out", required=True)
    p.set_defaults(fn=cmd_index)

    p = sub.add_parser("sign")
    p.add_argument("index")
    p.add_argument("--key", required=True)
    p.set_defaults(fn=cmd_sign)

    p = sub.add_parser("verify")
    p.add_argument("index")
    p.add_argument("--public-key", required=True)
    p.set_defaults(fn=cmd_verify)

    p = sub.add_parser("public-key")
    p.add_argument("--key", required=True)
    p.set_defaults(fn=cmd_public_key)

    a = ap.parse_args()
    try:
        return a.fn(a)
    except Problem as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    except subprocess.CalledProcessError as e:
        print(f"error: {' '.join(map(str, e.cmd))} failed ({e.returncode})", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
