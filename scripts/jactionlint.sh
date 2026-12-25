#!/usr/bin/env bash
# Run jactionlint, the workflow linter, at the version pinned in
# scripts/jactionlint-pin.txt: download the release archive for this platform
# into a cache outside the repository, check its sha256 against the pin, extract,
# and exec the binary with the given arguments (none: lint .github/workflows
# of the current directory, offline). `mise run lint-workflows` and CI's
# lint-workflows job run this.
#
# Neither the jdx/jactionlint action (its download is not verified) nor mise
# [tools] (mise.toml has none) is used: the pin file holds the hashes, as the
# other pins do. An archive whose hash differs is discarded, never extracted.
#
#   JACTIONLINT_PIN    pin file to read (tests); default scripts/jactionlint-pin.txt
#   JACTIONLINT_CACHE  cache directory; default
#                      ${XDG_CACHE_HOME:-$HOME/.cache}/lexime/jactionlint
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
pin=${JACTIONLINT_PIN:-$here/jactionlint-pin.txt}
read_pin() { bash "$here/read-pin.sh" "$pin" "$1" "$2" "$3"; }

version=$(read_pin 'version = "X.Y.Z"' '[0-9]+\.[0-9]+\.[0-9]+' version)

case "$(uname -s)/$(uname -m)" in
  Linux/x86_64) platform=linux_amd64 ;;
  Darwin/arm64) platform=darwin_arm64 ;;
  *)
    echo "jactionlint: no pinned release for $(uname -s)/$(uname -m) (see $pin)" >&2
    exit 1
    ;;
esac
want=$(read_pin "$platform = \"<sha256>\"" '[0-9a-f]{64}' "$platform")

dir=${JACTIONLINT_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/lexime/jactionlint}/$version/$platform
bin=$dir/jactionlint

if [[ ! -x $bin ]]; then
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  archive=jactionlint_${version}_${platform}.tar.gz
  curl --fail --silent --show-error --location --retry 3 \
    --output "$tmp/$archive" \
    "https://github.com/jdx/jactionlint/releases/download/v${version}/${archive}"
  if command -v sha256sum >/dev/null 2>&1; then
    got=$(sha256sum "$tmp/$archive")
  else
    got=$(shasum -a 256 "$tmp/$archive")
  fi
  got=${got%% *}
  if [[ $got != "$want" ]]; then
    echo "jactionlint: $archive sha256 is $got, the pin says $want" >&2
    exit 1
  fi
  mkdir "$tmp/x"
  tar -xzf "$tmp/$archive" -C "$tmp/x" jactionlint
  mkdir -p "$dir"
  # Atomic: a concurrent run never sees a half-written binary.
  mv "$tmp/x/jactionlint" "$bin.$$"
  mv "$bin.$$" "$bin"
  # Here, not left to the trap: the exec below replaces the shell without
  # running it.
  rm -rf "$tmp"
  trap - EXIT
fi

# --no-online: no network lookups in the lint itself, whatever JACTIONLINT_ONLINE says.
exec "$bin" --no-online "$@"
