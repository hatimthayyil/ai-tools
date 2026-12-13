#!/bin/sh
# A nextest setup script (see .config/nextest.toml): it points TMPDIR of the tests at a tmpfs
# folder, so the tests' temporary folders cost no disk writes. Only the tests' processes see it;
# the shell that runs nextest keeps its own TMPDIR.
#
# The folder is, in order: $XDG_RUNTIME_DIR/ai-tools-test, /dev/shm/ai-tools-test-<uid>. If neither
# can be made (macOS has neither), TMPDIR is left as it is. This script never fails the run.

# nextest gives the file that carries the variables it sets for the tests.
[ -n "${NEXTEST_ENV:-}" ] || exit 0

for dir in "${XDG_RUNTIME_DIR:+$XDG_RUNTIME_DIR/ai-tools-test}" "/dev/shm/ai-tools-test-$(id -u)"; do
    [ -n "$dir" ] || continue
    if mkdir -p "$dir" 2>/dev/null && chmod 700 "$dir" 2>/dev/null && [ -d "$dir" ] && [ -w "$dir" ]; then
        printf 'TMPDIR=%s\n' "$dir" >>"$NEXTEST_ENV"
        exit 0
    fi
done
exit 0
