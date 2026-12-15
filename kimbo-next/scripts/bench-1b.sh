#!/usr/bin/env bash
# Spike 1b pass bar: footprint and throughput of the release kimbo-next.
#
#   scripts/bench-1b.sh [--force] [--engine kimbo-vt|alacritty|both]
#                       [--runs N] [--scenarios "idle1 idle10 full10 cat238 throughput"]
#                       [--draw auto|real|forced] [--wait SECONDS] [--skip-build]
#
# Builds kimbo-next --release (and a second copy with the alacritty safety
# net, --features engine-alacritty), generates the input files in a temp
# dir with `kimbo-next --bench-gen` (kimbo-vt's feed_cat mix), runs each
# scenario with `kimbo-next --bench` and samples `footprint -p <pid>`
# (phys_footprint) every 250 ms for the peak and the settled final value.
# Prints one row per run, then a pass or fail line per bar.
#
# Drawing: gpui draws only a window AppKit reports visible, and throttles
# an inactive one, so with the screen locked the bench window draws almost
# nothing. --draw forced (the default, auto, picks it when the screen is
# locked) passes --bench-draw 120: the bench draws the window itself at
# 120 Hz (layout and paint; the Metal present is skipped). --draw real
# (auto on an unlocked screen) leaves frames to AppKit and passes
# --bench-focus: each run activates the bench and focuses its window, so it
# draws and presents like a window in use. Do not type or click while it
# runs (keys would reach the bench's isolated shell and spoil the numbers),
# and leave the window uncovered. A real-draw memory line whose window was
# not active says NO VERDICT. Forced draws, and the Metal present they
# skip, mean the footprint leaves out the drawable pool and in-flight
# buffers: memory verdicts from a forced run are provisional.
#
# Bars (decimal MB, 1 MB = 1,000,000 bytes):
#   throughput  at least 60 MB/s end to end (best of --runs)
#   idle1       footprint under 120 MB
#   idle10      footprint under 200 MB
#   full10      footprint under 200 MB
#   cat238      footprint peak under 200 MB (the kernel's phys_footprint_peak)
#
# Benches are trusted only at a 1-minute load under 4: after the build the
# script waits up to --wait seconds (default 300) for the load to drop
# under 4, then refuses unless --force, and records the load with every
# run.
#
# Safety: it only runs the kimbo-next it builds, with a temporary
# --data-dir, SHELL=/bin/sh, an empty ENV and a temporary HOME (also as
# CFFIXED_USER_HOME, so AppKit's own home lookups stay in it). It never
# starts or touches the installed Kimbo, and kills only what it started.
# It builds into CARGO_TARGET_DIR when set (default target/), so a
# release binary someone is running from target/ is left alone.
set -euo pipefail

FORCE=0
ENGINES="both"
RUNS=3
SCENARIOS="idle1 idle10 full10 cat238 throughput"
BUILD=1
DRAW=auto
WAIT=300
MAX_LOAD=4

while [ $# -gt 0 ]; do
  case "$1" in
    --force) FORCE=1 ;;
    --engine) ENGINES="$2"; shift ;;
    --runs) RUNS="$2"; shift ;;
    --scenarios) SCENARIOS="$2"; shift ;;
    --skip-build) BUILD=0 ;;
    --draw) DRAW="$2"; shift ;;
    --wait) WAIT="$2"; shift ;;
    -h|--help) sed -n '2,40p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done
case "$ENGINES" in
  both) ENGINES="kimbo-vt alacritty" ;;
  kimbo-vt|alacritty) ;;
  *) echo "--engine wants kimbo-vt, alacritty or both" >&2; exit 2 ;;
esac

cd "$(dirname "$0")/.."

screen_locked() {
  ioreg -n Root -d1 -a | grep -A1 CGSSessionScreenIsLocked | grep -q '<true/>'
}
LOCKED=no
if screen_locked; then LOCKED=yes; fi
case "$DRAW" in
  auto) if [ "$LOCKED" = yes ]; then DRAW=forced; else DRAW=real; fi ;;
  real|forced) ;;
  *) echo "--draw wants auto, real or forced" >&2; exit 2 ;;
esac
DRAW_ARGS=()
if [ "$DRAW" = forced ]; then DRAW_ARGS=(--bench-draw 120); else DRAW_ARGS=(--bench-focus); fi

load1() { sysctl -n vm.loadavg | awk '{print $2}'; }
above() { awk -v a="$1" -v b="$2" 'BEGIN { exit !(a > b) }'; }

WORK=$(mktemp -d "${TMPDIR:-/tmp}/kimbo-next-bench.XXXXXX")
CHILD=""
cleanup() {
  if [ -n "$CHILD" ] && kill -0 "$CHILD" 2>/dev/null; then
    kill "$CHILD" 2>/dev/null || true
    wait "$CHILD" 2>/dev/null || true
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

echo "# kimbo-next spike 1b bench"
echo "date: $(date '+%Y-%m-%d %H:%M:%S')"
echo "commit: $(git rev-parse --short HEAD)$(git diff --quiet HEAD -- . || echo ' (dirty)')"
echo "machine: $(sysctl -n machdep.cpu.brand_string), $(( $(sysctl -n hw.memsize) / 1073741824 )) GB, macOS $(sw_vers -productVersion)"
echo "screen locked: $LOCKED; drawing: $DRAW$( [ "$DRAW" = forced ] && echo ' (bench draws at 120 Hz, no present: memory verdicts provisional)')"
if [ "$DRAW" = real ]; then
  echo "NOTE: each run brings the bench window to the front with focus. Do not type or click until the script ends." >&2
fi

for engine in $ENGINES; do
  if [ "$BUILD" -eq 1 ]; then
    if [ "$engine" = alacritty ]; then
      cargo build --release --bin kimbo-next --features engine-alacritty >&2
    else
      cargo build --release --bin kimbo-next >&2
    fi
  fi
  cp "${CARGO_TARGET_DIR:-target}/release/kimbo-next" "$WORK/kimbo-next-$engine"
done

# Checked after the build, which itself loads the machine.
waited=0
while above "$(load1)" "$MAX_LOAD" && [ "$waited" -lt "$WAIT" ]; do
  sleep 10
  waited=$((waited + 10))
done
LOAD_START=$(load1)
if above "$LOAD_START" "$MAX_LOAD"; then
  if [ "$FORCE" -eq 0 ]; then
    echo "load $LOAD_START is above $MAX_LOAD: numbers would not be trusted. Wait, or pass --force." >&2
    exit 1
  fi
  echo "warning: load $LOAD_START is above $MAX_LOAD (--force); every number below is labelled with its load" >&2
fi

echo "load at start (1 min): $LOAD_START"
GEN="$WORK/kimbo-next-$(echo "$ENGINES" | awk '{print $1}')"
for s in $SCENARIOS; do
  case "$s" in
    cat238) "$GEN" --bench-gen cat --bench-out "$WORK/cat238.bin" --bench-bytes 238000000 ;;
    throughput) "$GEN" --bench-gen cat --bench-out "$WORK/throughput.bin" --bench-bytes 200000000 ;;
  esac
done

RESULTS="$WORK/results.tsv"
: > "$RESULTS"

# run_one ENGINE SCENARIO RUN: runs one bench, samples its footprint, and
# appends a row to $RESULTS.
run_one() {
  local engine=$1 scenario=$2 run=$3
  local out="$WORK/$engine-$scenario-$run.json"
  local data="$WORK/data-$engine-$scenario-$run"
  local log="$WORK/$engine-$scenario-$run.log"
  local file_args=()
  case "$scenario" in
    cat238|throughput) file_args=(--bench-file "$WORK/$scenario.bin") ;;
  esac
  mkdir -p "$data/home"
  local load
  load=$(load1)
  SHELL=/bin/sh ENV= HOME="$data/home" CFFIXED_USER_HOME="$data/home" KIMBO_NEXT_ENGINE="$engine" \
    "$WORK/kimbo-next-$engine" --bench "$scenario" --bench-out "$out" \
    --data-dir "$data" ${file_args[@]+"${file_args[@]}"} \
    ${DRAW_ARGS[@]+"${DRAW_ARGS[@]}"} >"$log" 2>&1 &
  CHILD=$!
  local peak=0 kpeak=0 final="" after=0 fp cur kp
  while kill -0 "$CHILD" 2>/dev/null; do
    if fp=$(footprint -f bytes --noCategories -p "$CHILD" 2>/dev/null); then
      cur=$(echo "$fp" | awk '/phys_footprint:/ {print $2}')
      kp=$(echo "$fp" | awk '/phys_footprint_peak:/ {print $2}')
      if [ -n "$cur" ]; then
        if [ "$cur" -gt "$peak" ]; then peak=$cur; fi
        if [ -n "$kp" ]; then kpeak=$kp; fi
        # Settled final value: the third sample after the result was
        # written (about 0.5 s later, inside the app's 2 s hold).
        if [ -f "$out" ]; then
          after=$((after + 1))
          if [ "$after" -le 3 ]; then final=$cur; fi
        fi
      fi
    fi
    sleep 0.25
  done
  local rc=0
  wait "$CHILD" || rc=$?
  CHILD=""
  if [ "$rc" -ne 0 ] || [ ! -f "$out" ]; then
    echo "$engine $scenario run $run failed (exit $rc):" >&2
    sed 's/^/  /' "$log" >&2
    printf '%s\t%s\t%s\t%s\tFAILED\n' "$engine" "$scenario" "$run" "$load" >> "$RESULTS"
    return
  fi
  # A run with no footprint sample after its result (or none at all) has
  # nothing to judge a memory bar by: a failed run, never a 0 MB pass.
  if [ -z "$final" ] || [ "$final" -eq 0 ] || [ "$peak" -eq 0 ]; then
    echo "$engine $scenario run $run: no settled footprint sample (final '${final}', peak $peak)" >&2
    printf '%s\t%s\t%s\t%s\tFAILED\n' "$engine" "$scenario" "$run" "$load" >> "$RESULTS"
    return
  fi
  python3 -I - "$out" "$engine" "$scenario" "$run" "$load" "$peak" "$kpeak" "$final" >> "$RESULTS" <<'PY'
import json, sys
out, engine, scenario, run, load, peak, kpeak, final = sys.argv[1:]
j = json.load(open(out))
print("\t".join(str(v) for v in [
    engine, scenario, run, load, "ok",
    j["seconds"], j["bytes"], j["mb_per_s"], j["frames"], j["engine_memory_bytes"],
    j["engine_memory_peak_bytes"], j["history_lines_min"], j["hibernated_tabs"],
    j["hibernate_ms_max"], j["hibernate_ms_mean"], int(final), int(peak), int(kpeak),
    j["window_active"], j["forced_draws"],
]))
PY
}

for engine in $ENGINES; do
  for scenario in $SCENARIOS; do
    n=1
    if [ "$scenario" = throughput ]; then n=$RUNS; fi
    for run in $(seq 1 "$n"); do
      run_one "$engine" "$scenario" "$run"
    done
  done
done

echo "load at end (1 min): $(load1)"
echo
python3 -I - "$RESULTS" "$MAX_LOAD" "$DRAW" <<'PY'
import sys
forced = sys.argv[3] == "forced"
rows = [l.rstrip("\n").split("\t") for l in open(sys.argv[1]) if l.strip()]
max_load = float(sys.argv[2])
MB = 1e6
print("| engine | scenario | run | load | seconds | MB/s | frames | engine MB | engine peak MB "
      "| history min | hibernated | hibernate ms max/mean | footprint final MB "
      "| footprint peak MB (sampled) | phys_footprint_peak MB | window active | forced draws |")
print("|" + "---|" * 17)
for r in rows:
    if r[4] != "ok":
        print(f"| {r[0]} | {r[1]} | {r[2]} | {r[3]} | FAILED |" + " |" * 12)
        continue
    (engine, scen, run, load, _, sec, nbytes, mbs, frames, emem, epeak, hist, hib,
     hmax, hmean, final, peak, kpeak, active, fdraws) = r
    print(f"| {engine} | {scen} | {run} | {load} | {float(sec):.3f} | {float(mbs):.1f} | {frames} "
          f"| {int(emem)/MB:.1f} | {int(epeak)/MB:.1f} | {hist} | {hib} "
          f"| {float(hmax):.1f}/{float(hmean):.1f} | {int(final)/MB:.1f} | {int(peak)/MB:.1f} "
          f"| {int(kpeak)/MB:.1f} | {active} | {fdraws} |")
print()

def ok(r): return r[4] == "ok"
fails = 0
for engine in dict.fromkeys(r[0] for r in rows):
    mine = [r for r in rows if r[0] == engine]
    def pick(scen): return [r for r in mine if r[1] == scen]
    def line(name, value, unit, bar, passed, loads, memory=False):
        global fails
        label = "PASS" if passed else "FAIL"
        if passed and memory and forced:
            label = "PASS (provisional: forced draws, no present)"
        if not passed: fails += 1
        hot = [l for l in loads if float(l) >= max_load]
        note = f" (load {', '.join(loads)}{', above ' + str(int(max_load)) if hot else ''})"
        print(f"{label} {engine} {name}: {value}{unit} (bar {bar}){note}")
    t = [r for r in pick("throughput") if ok(r)]
    if t:
        best = max(t, key=lambda r: float(r[7]))
        line("throughput best of " + str(len(t)), f"{float(best[7]):.1f}", " MB/s", ">= 60 MB/s",
             float(best[7]) >= 60, [r[3] for r in t])
    for scen, bar, col, what in [("idle1", 120, 15, "1 idle tab footprint"),
                                 ("idle10", 200, 15, "10 idle tabs footprint"),
                                 ("full10", 200, 15, "10 full tabs footprint"),
                                 ("cat238", 200, 17, "238 MB cat footprint peak")]:
        for r in pick(scen):
            if not ok(r):
                print(f"FAIL {engine} {what}: the run failed"); fails += 1; continue
            v = int(r[col]) / MB
            if not forced and r[18] != "True":
                print(f"NO VERDICT {engine} {what}: {v:.1f} MB, but the window was not active, "
                      "so it did not draw (screen locked, window covered, or focus taken away)")
                fails += 1; continue
            line(what, f"{v:.1f}", " MB", f"< {bar} MB", v < bar, [r[3]], memory=True)
    for scen in ["throughput"]:
        for r in pick(scen):
            if not ok(r):
                print(f"FAIL {engine} throughput run {r[2]}: the run failed"); fails += 1
sys.exit(1 if fails else 0)
PY
