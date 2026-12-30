#!/usr/bin/env bash
# restic's own commands on an idle runner: <restic> <parallel> <command> <wall> <user> <system>, in seconds.
# usage: restic.sh <restic of the tests> <the same with a cheap key derivation>
set -euo pipefail
export TIMEFORMAT='%R %U %S'
dir=$(mktemp -d)
export HOME=$dir XDG_CACHE_HOME=$dir/cache
echo secret >"$dir/key"
echo one >"$dir/file"
declare -A bin=([real]=$1 [cheap]=$2)

timed() { # kind parallel label args...
  local kind=$1 parallel=$2 label=$3 t
  shift 3
  t=$({ time "${bin[$kind]}" "$@" >/dev/null 2>&1; } 2>&1)
  echo "$kind $parallel $label $t"
}

for kind in real cheap; do
  for n in 1 2 3 4 5; do
    repo=$dir/$kind-$n
    r=(--repo "$repo" --password-file "$dir/key")
    timed $kind 1 version version
    timed $kind 1 init "${r[@]}" init
    timed $kind 1 cat-config "${r[@]}" cat config
    timed $kind 1 backup "${r[@]}" backup "$dir/file"
    timed $kind 1 snapshots "${r[@]}" snapshots
    echo "$kind key $(jq -c '{kdf, N, r, p}' "$repo"/keys/*)"
  done
  # Four at a time, as the tests run.
  for n in 1 2 3 4; do
    (for _ in 1 2 3 4 5; do
      timed $kind 4 cat-config --repo "$dir/$kind-$n" --password-file "$dir/key" cat config
      rm -rf "$dir/$kind-$n-init"
      timed $kind 4 init --repo "$dir/$kind-$n-init" --password-file "$dir/key" init
    done) &
  done
  wait
done
rm -rf "$dir"
