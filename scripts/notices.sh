#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Write the third-party licence notices that ship with every build:
#   scripts/notices.sh OUT
# The Rust crates' licences come from cargo-about (packaging/about.toml,
# covering every platform a release targets); the interface font's licence
# is added at the end.
set -euo pipefail
out=${1:?usage: scripts/notices.sh OUT}
cd "$(dirname "$0")/.."
command -v cargo-about >/dev/null || {
    echo "needs cargo-about: cargo install cargo-about --features cli" >&2
    exit 1
}
mkdir -p "$(dirname "$out")"
cargo about generate --locked -c packaging/about.toml --workspace packaging/about.hbs -o "$out"
{ printf -- '-%.0s' {1..80}; printf '\n'; cat packaging/fira-mono-OFL.txt; } >> "$out"
