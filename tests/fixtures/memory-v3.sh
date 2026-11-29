#!/usr/bin/env bash
# Remakes memory-v3.bundle, a format-3 memory as refs/ai/memory, and memory-v3/, what ai prints
# from it. Both are made by the format-3 store: ai built with nix from commit $rev, below. Each
# file in memory-v3/ is one command: `$ <args of ai memory>`, split at spaces, then its output.
# The view is over one 20,000-byte part, so it is taken whole.
#
# The memory holds 160 notes: 96 imported over eight days, then 64 noted from a project's git
# repository or from no repository, under two agents. A fake `claude` writes each summary,
# naming the notes it covers and its model; a summary whose two lines fit one is them joined.
# Tree 1, saved, is sonnet's over the first 128 notes. Tree 2, current, is a copy of it in
# which haiku rewrote every summary above notes 32..63, joined ones too, then built on to all
# 160 notes. Tree 3, being built, is a copy of tree 2 with one stale mark, on 0+128.
#
# Usage: tests/fixtures/memory-v3.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
rev=a784b00fedd0be5b3ef82561414c96dc14ba0e89
ai=$(nix build --builders '' --no-link --print-out-paths \
  "git+file://$(git -C "$here" rev-parse --show-toplevel)?rev=$rev#ai")/bin/ai

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/home/.ai" "$tmp/bin" "$tmp/elsewhere"
base_path=$PATH

# A fake `claude`: answers each message with a summary of the notes it names.
cat >"$tmp/bin/claude" <<EOF
#!$(command -v bash)
EOF
cat >>"$tmp/bin/claude" <<'EOF'
model= session= prev=
for a in "$@"; do
  case $prev in
  --model) model=$a ;;
  --session-id) session=$a ;;
  esac
  prev=$a
done
while IFS= read -r line; do
  ids=$(grep -o 'W-[0-9]*' <<<"$line" | cut -c3- | sort -n)
  r="W-$(head -1 <<<"$ids")..W-$(tail -1 <<<"$ids") ($model): the widget team's notes on its cache, retries, release steps and review rota; each decision names its owner and reason, later notes overrule earlier ones where they disagree, and the open questions on defaults and timeouts are left for the next session."
  printf '{"type":"result","is_error":false,"result":"%s","stop_reason":"end_turn","session_id":"%s"}\n' "$r" "$session"
done
EOF
chmod +x "$tmp/bin/claude"

# Runs a command in directory $1 with only the environment named here: a scratch home and
# memory, the fake claude first on PATH, UTC.
at() {
  local dir=$1
  shift
  (cd "$dir" && env -i HOME="$tmp/home" PATH="$tmp/bin:$base_path" TZ=UTC LANG=C.UTF-8 \
    GIT_CONFIG_NOSYSTEM=1 AI_MEMORY_DIR="$tmp/m" AI_MEMORY_SUMMARISE=0 AI_NOTES_SUMMARISE=0 \
    "$@")
}

memory() {
  at "$tmp/elsewhere" "$ai" memory "$@" >/dev/null
}

subjects=("The widget cache" "The retry policy" "The release checklist" "The review rota"
  "The config loader" "The sync job" "The metrics export" "The login flow")
predicates=("keys on the user id and the locale, so a change of language reloads it"
  "waits 2, 4 and 8 seconds between tries, then gives up with a clear error"
  "runs on every tagged commit and blocks the release until each step is ticked"
  "rotates weekly, and whoever is on it answers review requests within a day"
  "reads the project's ai.toml, then the user's, and the later file wins per key"
  "runs hourly, takes a lock first, and skips a run while the last one still runs"
  "writes one line per counter and drops counters nobody read for thirty days"
  "keeps a session for a week and asks again after a password change")

# Note i. Notes 10, 11, 60, 61, 140 and 141 are short, so each of their pairs fits one line;
# every other note is long enough that its pair needs the model, and so is every summary the
# fake writes.
note() {
  local i=$1 s=${subjects[$1 % 8]} p=${predicates[$1 / 8 % 8]}
  case $i in
  10 | 11 | 60 | 61 | 140 | 141) echo "W-$i: $s is settled." ;;
  *) echo "W-$i: $s $p. Noted so the next agent need not find it again: read its tests before changing it, since several of them depend on this behaviour and fail without saying why, and ask before changing its defaults." ;;
  esac
}

memory init
for i in $(seq 0 95); do
  echo "2026-10-0$((i / 12 + 1)) $(note "$i")"
done >"$tmp/import.txt"
memory import "$tmp/import.txt"

# The project the agents note from: a git repository with a remote and an ai.toml.
w=$tmp/widget
at "$tmp" git init -q -b main "$w"
at "$w" git remote add origin git@example.com:acme/widget.git
printf '[project]\nid = "project_01jdzc8b3ffy9t2qv6cwnrmxk4"\nname = "widget"\n' >"$w/ai.toml"
at "$w" git add ai.toml
at "$w" GIT_AUTHOR_DATE=2026-10-01T00:00:00Z GIT_COMMITTER_DATE=2026-10-01T00:00:00Z \
  git -c user.name=T -c user.email=t@t commit -q -m init

claude=(AI_AGENT=claude-code AI_MODEL=claude-opus-4-1 AI_SESSION=0b7c1e6a-3f8d-4c2b-9a5e-6d4f2b8c1a90)
codex=(AI_AGENT=codex AI_MODEL=gpt-5-codex AI_SESSION=019a2f3c-7d41-7b20-8e6a-5c9d0f1b2e47)
for i in $(seq 96 127); do
  at "$w" "${claude[@]}" "$ai" memory note "$(note "$i")" >/dev/null
done

memory build
memory tree rebuild 32..64
printf '[summariser]\nmodel = "haiku"\n' >"$tmp/home/.ai/ai.toml"
memory build
memory tree use 2

at "$w" git checkout -q -b feat/sync-lock
for i in $(seq 128 159); do
  if ((i < 144)); then
    at "$tmp/elsewhere" "${codex[@]}" "$ai" memory note "$(note "$i")" >/dev/null
  else
    at "$w" "${claude[@]}" "$ai" memory note "$(note "$i")" >/dev/null
  fi
done
memory build
memory tree reroll 0+128

rm -f "$here/memory-v3.bundle"
at "$tmp" git --git-dir="$tmp/m" bundle create -q "$here/memory-v3.bundle" refs/ai/memory

# What it prints from a fresh store made from the bundle.
at "$tmp" git init -q --bare "$tmp/v"
at "$tmp" git --git-dir="$tmp/v" fetch -q "$here/memory-v3.bundle" refs/ai/memory:refs/ai/memory
out=$here/memory-v3
rm -rf "$out"
mkdir "$out"
expect() {
  local name=$1
  shift
  echo "\$ $*" >"$out/$name"
  at "$tmp/elsewhere" AI_MEMORY_DIR="$tmp/v" "$ai" memory "$@" >>"$out/$name" 2>"$tmp/err"
  [ ! -s "$tmp/err" ] || {
    echo "ai memory $* wrote to stderr:" >&2
    cat "$tmp/err" >&2
    exit 1
  }
}
expect view view --whole
expect grep grep sync
expect zoom-note zoom 150
expect show-note show 150
expect zoom-summary zoom 32+32
expect show-summary show 32+32
