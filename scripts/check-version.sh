#!/usr/bin/env bash
# Tag ↔ version consistency, WITHOUT compiling (git, grep and sed only).
#
#   bash scripts/check-version.sh
#
# Rule: the version of Cargo.toml must never be lower than the latest `v*` tag of the
# repository (a tag must always be cut at the version it names; a version bumped after
# a release is fine). Exit 0: consistent, or no `v*` tag found (shallow clone, first
# release); exit 1: the manifest is behind the latest tag.
set -u
cd "$(dirname "$0")/.." || exit 2

if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  echo "OK: not a git checkout, nothing to compare."
  exit 0
fi

version=$(grep -m1 '^version = "' Cargo.toml | sed 's/^version = "\(.*\)"$/\1/')
if [ -z "$version" ]; then
  echo "✗ cannot read the version from Cargo.toml"
  exit 1
fi

latest=$(git tag --list 'v*' --sort=-v:refname | head -n 1)
if [ -z "$latest" ]; then
  echo "OK: no v* tag found (Cargo.toml says $version)."
  exit 0
fi

if [ "v$version" != "$latest" ] && [ "$(printf '%s\n' "v$version" "$latest" | sort -V | head -n 1)" = "v$version" ]; then
  echo "✗ Cargo.toml says $version but the latest tag is $latest: bump the version (or retag)."
  exit 1
fi
echo "OK: Cargo.toml ($version) is not behind the latest tag ($latest)."
