#!/usr/bin/env bash
set -euo pipefail

log="${TMPDIR:-/tmp}/tmuxtui-caffeinate-lid-$$.log"
interval="${TMUXTUI_CAFFEINATE_INTERVAL:-0.2}"
threshold="${TMUXTUI_CAFFEINATE_MAX_GAP:-2.0}"

cleanup() {
  if [ -n "${watcher_pid:-}" ]; then
    kill "$watcher_pid" 2>/dev/null || true
  fi
}
trap cleanup EXIT INT TERM

: >"$log"
perl -MTime::HiRes=time,sleep -e '$|=1; my $i=shift; while (1) { printf "%.6f\n", time; sleep $i }' "$interval" >"$log" &
watcher_pid=$!

cat <<EOF
heartbeat log: $log

1. In tmuxtui, select this window and press c to caffeinate it.
2. Press Enter here.
3. Close the lid for about 5 seconds.
4. Open the lid, decaffeinate the window in tmuxtui, then press Enter here again.
EOF

read -r -p "Press Enter after caffeinating this window: "
start_count=$(wc -l <"$log" | tr -d ' ')
read -r -p "Press Enter after reopening the lid and decaffeinating: "

kill "$watcher_pid" 2>/dev/null || true
wait "$watcher_pid" 2>/dev/null || true
watcher_pid=""

awk -v threshold="$threshold" -v start_count="$start_count" '
  NR <= start_count { next }
  previous > 0 {
    gap = $1 - previous
    if (gap > max_gap) max_gap = gap
  }
  { previous = $1; count++ }
  END {
    if (count < 2) {
      print "result: inconclusive"
      print "reason: not enough heartbeat samples after caffeination"
      exit 2
    }
    printf "max heartbeat gap: %.3fs\n", max_gap
    if (max_gap <= threshold) {
      print "result: caffeinate appears to have worked"
      exit 0
    }
    print "result: caffeinate did not prevent a sleep-sized pause"
    exit 1
  }
' "$log"
