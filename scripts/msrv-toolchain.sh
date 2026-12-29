#!/usr/bin/env bash
# Print the toolchain of the declared MSRV: `rust-version = "X.Y"` in
# engine/Cargo.toml as X.Y.0, the oldest compiler it promises to build on.
# The argument exists so the refusal path can be exercised on another file.
set -euo pipefail

version=$(bash "$(dirname "$0")/read-pin.sh" \
  "${1:-engine/Cargo.toml}" 'rust-version = "X.Y"' '[0-9]+\.[0-9]+' rust-version)
printf '%s.0\n' "$version"
