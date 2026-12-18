#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# The source of exactly this commit: dist/wakeline-VERSION-source.tar.gz (the
# Arch package builds from it, and the other archives ship with it).
# Refuses a tree with changes, as the archive is of HEAD and wouldn't be what
# a build from this checkout is.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
if [[ -n "$(git status --porcelain)" && -z ${WAKELINE_DIRTY_OK:-} ]]; then
    echo "dist.sh: the tree has changes; commit them (or set WAKELINE_DIRTY_OK=1 to archive HEAD anyway)" >&2
    exit 1
fi
mkdir -p dist
git archive --format=tar.gz --prefix="wakeline-$version/" -o "dist/wakeline-$version-source.tar.gz" HEAD
echo "dist/wakeline-$version-source.tar.gz"
