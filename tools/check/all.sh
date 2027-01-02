#!/bin/bash
# Every check, in about seven minutes on battery. Ends with "ALL OK" or the number of failed parts.
cd "$(dirname "$0")/../.." || exit 1
cargo build --features driver 2>&1 | grep -E '^(error|warning)' -A12
[ "${PIPESTATUS[0]}" = 0 ] || { echo "BUILD FAILED"; exit 1; }
failed=0
batch() { # Runs its arguments at the same time and waits for them.
  local jobs=() job; for job in "$@"; do bash -c "$job" & jobs+=($!); done
  for job in "${jobs[@]}"; do wait "$job" || failed=$((failed + 1)); done
}
run=tools/check/run.sh
# Compiling, or too many windows at once, makes scenarios miss their time: `window` first of all.
batch "! cargo clippy --features driver -- -D warnings 2>&1 | grep -E '^(error|warning)' -A8" \
  "set -o pipefail; cargo test --features driver 2>&1 | grep -E '^test result|panicked|left:|right:|^error'"
# `processes` and `settings` each start a `sleep` of their own as an app: keep them apart.
batch "$run tasks" "$run table" "$run processes" "$run view"
batch "$run performance" "$run settings" "$run system" "$run newtask"
batch "$run accept" "$run refuse" "$run columns" "$run columns_small"
batch "$run about" "$run links" "$run details"
# Four windows at a time: beside other desktops some of them don't open for many seconds.
batch "$run pages" "timeout 50 unshare -Urn python3 tools/check/traffic.py"
batch "$run window" "$run performance_dark" "$run scheduling"
batch "$run startup" "$run power" "$run desktop_dark"
batch "$run desktop" "$run desktop_wayland" "$run language_tray"
batch "$run tray" "$run tray_wayland" "$run shortcut"
batch "$run hardware" "$run summary" "$run users_small" "$run minimized"
batch "$run renderer"
batch "$run updates" "$run updates_small" "$run update_install"
batch "$run cards" "$run cards_dark"
batch "$run users" "$run history" "$run history_dark"
batch "$run resources" "$run resources_dark" "$run waits" "$run waits_small"
batch "$run language" "$run language_pages" "$run language_small" "$run language_cards" "$run language_dialogs"
batch "$run language_menu" "$run scripts_fallback" "$run scripts_chosen" "$run scripts_long"
# The private desktops leave a few helpers behind; only those carry this folder in their settings.
for p in /proc/[0-9]*; do
  tr '\0' '\n' < "$p/environ" 2>/dev/null | grep -qxE "XDG_CONFIG_HOME=$PWD/target/check/(kwin|cfg-shortcut)" && kill "${p#/proc/}"
done 2>/dev/null
[ $failed = 0 ] && echo "ALL OK" || { echo "$failed PARTS FAILED"; exit 1; }
