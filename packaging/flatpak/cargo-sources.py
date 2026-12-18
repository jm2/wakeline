#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# Adapted from the sibling project Transom's build-aux/flatpak/cargo-sources.py.
"""Write flatpak-builder sources that vendor every crates.io dependency in
Cargo.lock, so the Flatpak builds offline (as Flathub requires). Each crate
is fetched from static.crates.io and checked against Cargo.lock's SHA-256.

Usage: packaging/flatpak/cargo-sources.py Cargo.lock > packaging/flatpak/cargo-sources.json
(release.yml writes it before each Flatpak build, so it always matches the
lockfile; it isn't committed.)
"""
import json
import sys
import tomllib

with open(sys.argv[1] if len(sys.argv) > 1 else "Cargo.lock", "rb") as f:
    lock = tomllib.load(f)
sources = []
for pkg in lock["package"]:
    src = pkg.get("source", "")
    if not src:
        continue  # a workspace crate
    if src != "registry+https://github.com/rust-lang/crates.io-index":
        sys.exit(f"unsupported source for {pkg['name']}: {src}")
    name, ver, sha = pkg["name"], pkg["version"], pkg["checksum"]
    dest = f"cargo/vendor/{name}-{ver}"
    sources.append({
        "type": "archive",
        "archive-type": "tar-gzip",
        "url": f"https://static.crates.io/crates/{name}/{name}-{ver}.crate",
        "sha256": sha,
        "dest": dest,
    })
    sources.append({
        "type": "inline",
        "contents": json.dumps({"package": sha, "files": {}}),
        "dest": dest,
        "dest-filename": ".cargo-checksum.json",
    })
sources.append({
    "type": "inline",
    "contents": '[source.vendored-sources]\ndirectory = "cargo/vendor"\n\n'
                '[source.crates-io]\nreplace-with = "vendored-sources"\n',
    "dest": "cargo",
    "dest-filename": "config.toml",
})
json.dump(sources, sys.stdout, indent=2)
print()
