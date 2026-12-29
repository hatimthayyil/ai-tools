#!/bin/sh
# A nextest setup script (see .config/nextest.toml): it points TMPDIR of the tests at a folder in
# $XDG_RUNTIME_DIR, which is in memory, so the tests' temporary folders cost no disk writes. Where
# that folder cannot be made (macOS), TMPDIR is left as it is. NEXTEST_ENV is nextest's file for the
# tests' variables.
dir="$XDG_RUNTIME_DIR/ai-tools-test"
if [ -n "$XDG_RUNTIME_DIR" ] && mkdir -p "$dir" && chmod 700 "$dir"; then
    echo "TMPDIR=$dir" >>"$NEXTEST_ENV"
fi 2>/dev/null
