#!/usr/bin/env bash
# Tests for scripts/check-sources.sh, the screen's refusal of dependency
# sources it cannot vet, and (last section) for the allowlist check in
# scripts/check-quarantine.sh. Run by CI's screen job, before the screen
# itself, and by `mise run test-check-sources`.
#
# Each check-sources case is a real cargo tree (engine/Cargo.toml + Cargo.lock), run from
# its root. The git dependency is a local file:// repository, so the
# fixtures need no network. The spelling cases are why the check reads the lock
# through cargo: each passed a line pattern in #345, and cargo reads them all
# the same way.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
check="$repo/scripts/check-sources.sh"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fails=0

# A crate in a local git repository, for the git-dependency cases.
mkdir -p "$tmp/gitdep/src"
printf '[package]\nname = "gitdep"\nversion = "0.1.0"\nedition = "2021"\n' >"$tmp/gitdep/Cargo.toml"
: >"$tmp/gitdep/src/lib.rs"
git -C "$tmp/gitdep" init -q
git -C "$tmp/gitdep" add -A
git -C "$tmp/gitdep" -c user.email=test@example.com -c user.name=test commit -qm init

# fixture [<dependencies line>]: a fresh tree with a generated Cargo.lock.
# (mktemp, not a counter: this runs in a $(...) subshell, which would lose it.)
fixture() {
  local dir
  dir=$(mktemp -d "$tmp/case.XXXXXX")
  mkdir -p "$dir/engine/src"
  printf '[package]\nname = "fx"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\n%s\n' \
    "${1:-}" >"$dir/engine/Cargo.toml"
  : >"$dir/engine/src/lib.rs"
  (cd "$dir/engine" && cargo generate-lockfile -q)
  echo "$dir"
}

GITDEP="gitdep = { git = \"file://$tmp/gitdep\" }"

# expect <name> <want exit: 0 or fail> <want text in the output> <dir>
expect() {
  local name=$1 want=$2 line=$3 dir=$4 rc=0
  # $(fixture ...) is an argument, so set -e does not catch its failure; an
  # empty dir would otherwise run the case wherever this script stands.
  if [[ ! -d $dir ]]; then
    echo "FAIL $name"
    echo "     no fixture directory"
    fails=$((fails + 1))
    return
  fi
  (cd "$dir" && bash "$check") >"$tmp/out" 2>&1 || rc=$?
  if { [[ $want == 0 && $rc -eq 0 ]] || [[ $want == fail && $rc -ne 0 ]]; } &&
    grep -qF -- "$line" "$tmp/out"; then
    echo "ok   $name"
  else
    echo "FAIL $name"
    echo "     want: exit $want, output containing: $line"
    echo "     got:  exit $rc, output: $(cat "$tmp/out")"
    fails=$((fails + 1))
  fi
}

# --- Cargo.lock ---
expect "no dependencies passes" 0 "sources: crates.io only" "$(fixture)"
expect "the repository's own Cargo.lock passes" 0 "sources: crates.io only" "$repo"
expect "git dependency" fail "  - gitdep 0.1.0 git+file://" "$(fixture "$GITDEP")"
indented=$(fixture "$GITDEP")
sed -i.bak -e 's/^name = /  name = /' -e 's/^version = /  version = /' \
  -e 's/^source = /  source = /' "$indented/engine/Cargo.lock"
expect "git dependency, lock keys indented (#345)" fail "  - gitdep 0.1.0 git+file://" "$indented"
quoted=$(fixture "$GITDEP")
sed -i.bak -e 's/^source = /"source" = /' "$quoted/engine/Cargo.lock"
expect "git dependency, lock key quoted" fail "  - gitdep 0.1.0 git+file://" "$quoted"
missing=$(fixture)
rm "$missing/engine/Cargo.lock"
expect "missing Cargo.lock" fail "--locked" "$missing"

# --- cargo configs: any inside the repository is refused, whatever it says ---
for cfg in engine/.cargo/config.toml engine/.cargo/config .cargo/config.toml .cargo/config; do
  dir=$(fixture)
  mkdir -p "$dir/$(dirname "$cfg")"
  printf '[build]\nrustflags = []\n' >"$dir/$cfg"
  expect "$cfg" fail "sources: $cfg is a cargo config inside the repository" "$dir"
done
# The #345 spelling, and include (re-gate): refused before anything is parsed.
dir=$(fixture)
mkdir -p "$dir/engine/.cargo"
printf 'include = ["mirror.toml"]\n' >"$dir/engine/.cargo/config.toml"
printf '["source".crates-io]\nreplace-with = "v"\n' >"$dir/engine/.cargo/mirror.toml"
expect "config with include of a source replacement" fail "is a cargo config inside the repository" "$dir"

# --- quarantine allowlist: every entry matches a locked package (#383) -------
# cargo is a stub that prints the metadata of a lock with foo 1.0.0, bar 2.0.0
# and a path crate, and curl one that always fails, so no case needs the
# network. The fixtures are not git repositories, so the script finds no base
# and checks every package.
check="$repo/scripts/check-quarantine.sh"
mkdir "$tmp/stub"
cat >"$tmp/stub/cargo" <<'STUB'
#!/bin/sh
echo '{"packages":[
{"name":"foo","version":"1.0.0","source":"registry+https://github.com/rust-lang/crates.io-index"},
{"name":"bar","version":"2.0.0","source":"registry+https://github.com/rust-lang/crates.io-index"},
{"name":"local","version":"0.1.0","source":null}]}'
STUB
printf '#!/bin/sh\nexit 1\n' >"$tmp/stub/curl"
chmod +x "$tmp/stub/cargo" "$tmp/stub/curl"
PATH="$tmp/stub:$PATH"
export XDG_CACHE_HOME="$tmp/cache" GIT_CEILING_DIRECTORIES="$tmp"
unset SCREEN_POLICY_REF QUARANTINE_DAYS

# allowlist <lines>: a tree with that [allow] table.
allowlist() {
  local dir
  dir=$(mktemp -d "$tmp/case.XXXXXX")
  mkdir "$dir/engine"
  printf '[allow]\n%s\n' "$1" >"$dir/engine/quarantine-allowlist.toml"
  echo "$dir"
}

both=$'foo = "1.0.0"\nbar = "2.0.0"'
expect "allowlist: every entry matches" 0 "quarantine: foo@1.0.0 — allowed" "$(allowlist "$both")"
expect "allowlist: a version the lock moved past" fail "  - foo 0.9.0" \
  "$(allowlist "$both"$'\nfoo = "0.9.0"')"
expect "allowlist: a crate not in the lock" fail "  - gone 1.0.0" "$(allowlist "$both"$'\ngone = "1.0.0"')"
expect "allowlist: a path crate is not a match" fail "  - local 0.1.0" "$(allowlist "$both"$'\nlocal = "0.1.0"')"
# Lines that are not entries under [allow] are refused, not skipped.
for line in 'gone "1"' 'gone = ""' '[other]' '  [allow]'; do
  expect "allowlist: unreadable line: $line" fail "  - $line" "$(allowlist "$both"$'\n'"$line")"
done
dir=$(allowlist "$both")
printf 'gone = "1.0.0"\n[allow]\n%s\n' "$both" >"$dir/engine/quarantine-allowlist.toml"
expect "allowlist: entry above [allow]" fail '  - gone = "1.0.0"' "$dir"
# A stale entry fails even when the lock has not changed against the base (the
# early exit), and not under SCREEN_POLICY_REF, where the two files come from
# different trees.
dir=$(allowlist "$both"$'\ngone = "1.0.0"')
printf '[[package]]\nname = "%s"\nversion = "%s"\nsource = "registry+x"\n\n' foo 1.0.0 bar 2.0.0 \
  >"$dir/engine/Cargo.lock"
git -C "$dir" init -q
git -C "$dir" add -A
git -C "$dir" -c user.email=test@example.com -c user.name=test commit -qm init
git -C "$dir" update-ref refs/remotes/origin/main HEAD
expect "allowlist: stale entry, lock unchanged" fail "  - gone 1.0.0" "$dir"
export SCREEN_POLICY_REF=origin/main
expect "allowlist: stale entry under SCREEN_POLICY_REF" 0 "no new/changed deps" "$dir"
unset SCREEN_POLICY_REF

if [[ $fails -gt 0 ]]; then
  echo "check-sources-test: $fails failed"
  exit 1
fi
echo "check-sources-test: all passed"
