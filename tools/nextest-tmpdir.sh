#!/bin/sh
# A nextest setup script (see .config/nextest.toml): it points TMPDIR of the tests at a tmpfs
# folder, so the tests' temporary folders cost no disk writes. Where neither folder can be made
# (macOS), TMPDIR is left as it is. NEXTEST_ENV is nextest's file for the tests' variables.
for dir in ${XDG_RUNTIME_DIR:+"$XDG_RUNTIME_DIR/ai-tools-test"} "/dev/shm/ai-tools-test-$(id -u)"; do
    if mkdir -p "$dir" && chmod 700 "$dir"; then
        echo "TMPDIR=$dir" >>"$NEXTEST_ENV"
        break
    fi
done 2>/dev/null
