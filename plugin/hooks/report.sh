#!/bin/sh
# Thin wrapper invoked by the shiibar-cc Claude Code plugin's hooks (see
# hooks.json next to this file, wired up via "${CLAUDE_PLUGIN_ROOT}"/hooks/report.sh).
# It runs `shiibar-cc-hook <event>` with the hook JSON on stdin.
# shiibar-cc-hook collects what can only be read inside the session (the
# hook JSON, the event name, the pid and tty of the claude process, a few
# environment variables) and sends it to the daemon, which makes every
# decision (DESIGN.md §4.1). No external tools (nc/jq) are used.
#
# Must never disturb Claude Code: if `shiibar-cc-hook` isn't on PATH, or it
# fails for any reason, this script still exits 0.

event="$1"

if ! command -v shiibar-cc-hook >/dev/null 2>&1; then
    exit 0
fi

shiibar-cc-hook "$event" || true
exit 0
