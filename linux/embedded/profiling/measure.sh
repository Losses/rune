#!/usr/bin/env bash
# Measures a running process for a while: frames presented, CPU per thread,
# whole-system CPU, average CPU and GPU frequency, GPU load and SoC temperature.
#
#   measure.sh [seconds] [process name]     (defaults: 20, flutter-pi)
#
# Frames presented are the display's vblank events with a page flip
# (drm:drm_vblank_event_delivered), counted with perf; perf runs through sudo.
# Threads are listed by id: several of the engine's threads share a name (such
# as io.flutter.ui), and a sum by name mixes them.
#
# The GPU is the devfreq device in RUNE_GPU_DEVFREQ, as in rune-kiosk.conf, or
# else the first device under /sys/class/devfreq whose name contains "gpu".
set -u

seconds="${1:-20}"
name="${2:-flutter-pi}"
pid="$(pidof -s "$name")" || { echo "$name is not running" >&2; exit 1; }
ticks_per_second="$(getconf CLK_TCK)"

gpu="${RUNE_GPU_DEVFREQ:-}"
if [ -z "$gpu" ]; then
    for d in /sys/class/devfreq/*gpu*; do [ -d "$d" ] && { gpu="$d"; break; }; done
fi

thread_ticks() {
    for t in /proc/"$pid"/task/*; do
        # utime and stime, counted after the name, which may hold spaces.
        printf '%s %s %s\n' "${t##*/}" "$(tr ' ' '_' < "$t/comm")" "$(sed 's/^.*) //' "$t/stat" | awk '{print $12 + $13}')"
    done | sort -k1,1
}
system_ticks() { awk '/^cpu /{busy = $2 + $3 + $4 + $7 + $8; print busy, busy + $5 + $6}' /proc/stat; }
cpu_time_in_state() {
    local f=/sys/devices/system/cpu/cpu0/cpufreq/stats/time_in_state
    [ -r "$f" ] && cat "$f"
}
temperature() { cat /sys/class/thermal/thermal_zone0/temp 2>/dev/null || echo 0; }

threads0="$(thread_ticks)"; system0="$(system_ticks)"; freq0="$(cpu_time_in_state)"; temp0="$(temperature)"

samples="$(mktemp)"
if [ -n "$gpu" ]; then
    ( end=$((SECONDS + seconds)); while [ "$SECONDS" -lt "$end" ]; do cat "$gpu/load"; sleep 0.5; done ) > "$samples" &
    sampler=$!
fi
flips="$(sudo perf stat -a -x, -e drm:drm_vblank_event_delivered -- sleep "$seconds" 2>&1 \
    | awk -F, '/drm_vblank_event_delivered/{print $1}')"
[ -n "$gpu" ] && wait "$sampler" 2>/dev/null

threads1="$(thread_ticks)"; system1="$(system_ticks)"; freq1="$(cpu_time_in_state)"; temp1="$(temperature)"

echo "== $name ($pid), ${seconds} s"
awk -v f="${flips:-0}" -v d="$seconds" 'BEGIN{printf "frames presented: %d (%.1f/s)\n", f, f / d}'
echo "-- threads (% of one core, 0.5 and above)"
join <(echo "$threads0") <(echo "$threads1") | awk -v d="$seconds" -v t="$ticks_per_second" '
    { p = ($5 - $3) / t / d * 100; total += p; if (p >= 0.5) printf "  %-7s %-18s %6.1f\n", $1, $2, p }
    END { printf "  %-26s %6.1f\n", "total", total }'
paste <(echo "$system0") <(echo "$system1") | awk '{printf "system CPU busy: %.1f%%\n", ($3 - $1) / ($4 - $2) * 100}'
if [ -n "$freq0" ]; then
    paste <(echo "$freq0") <(echo "$freq1") | awk '{dt = $4 - $2; s += dt; w += dt * $1}
        END {if (s > 0) printf "average CPU frequency (cpu0): %.0f MHz\n", w / s / 1000}'
fi
if [ -n "$gpu" ]; then
    awk -F'[@H]' -v gov="$(cat "$gpu/governor")" '{l += $1; f += $2; n++}
        END {if (n) printf "GPU load: %.1f%%, average frequency %.0f MHz, governor %s\n", l / n, f / n / 1e6, gov}' "$samples"
fi
echo "SoC temperature: $((temp0 / 1000)) -> $((temp1 / 1000)) C"
rm -f "$samples"
