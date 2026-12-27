#!/bin/bash
# run.sh NAME: runs one scenario from scenarios.py in a private, invisible desktop.
cd "$(dirname "$0")/../.." || exit 1
out=$PWD/target/check; mkdir -p "$out/kwin" "$out/shots"
export XDG_CONFIG_HOME=$out/kwin PYTHONDONTWRITEBYTECODE=1
# KWin starts what a shortcut belongs to, so it has to look where the program writes.
[ "$1" = shortcut ] && { rm -rf "$out/cfg-shortcut"; mkdir -p "$out/cfg-shortcut/data"; export XDG_CONFIG_HOME=$out/cfg-shortcut XDG_DATA_HOME=$out/cfg-shortcut/data; }
timeout -k 3 90 dbus-run-session -- kwin_wayland --virtual --width 1400 --height 950 --no-lockscreen \
  --xwayland --socket "tm-$1-$$" --exit-with-session "python3 $PWD/tools/check/scenarios.py $1" \
  > "$out/$1.log" 2>&1 < /dev/null
grep -E '^(ok|FAIL|note)' "$out/$1.log" | sed "s/^/[$1] /"
grep -q '^done' "$out/$1.log" || { echo "[$1] FAIL did not finish; see target/check/$1.log"; exit 1; }
! grep -q '^FAIL' "$out/$1.log"
