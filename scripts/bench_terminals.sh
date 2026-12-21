#!/usr/bin/env bash
# Benchmarks termway inside every locally installed terminal emulator.
#
# For each terminal found, it launches `termway --profile -- <client>` for DURATION seconds and
# collects the `--profile` JSON (TERMWAY_PROFILE_FILE). Terminal decode speed feeds back as PTY
# backpressure, so Write p99 / encode stalls / dropped frames reflect the real terminal.
#
# Launch mode (default) needs a graphical session (WAYLAND_DISPLAY or DISPLAY) to open terminals.
# --here mode needs no display: it runs inside the terminal you are already in (e.g. WezTerm ->
# ssh -> this host), so it also works over SSH. termway brings its own Wayland/XWayland, so the
# host needs no display either way. Not suitable for headless CI.
#
# Usage:
#   scripts/bench_terminals.sh [--duration SECS] [--client CMD] [--termway PATH] [--out DIR] [--terminals "kitty wezterm"]
#   scripts/bench_terminals.sh --here [--label NAME] ...   # measure the current terminal
#
# Environment overrides: DURATION, CLIENT, TERMWAY_BIN, OUT_DIR, TERMINALS
set -u

DURATION="${DURATION:-12}"
CLIENT="${CLIENT:-}"
TERMWAY_BIN="${TERMWAY_BIN:-}"
OUT_DIR="${OUT_DIR:-}"
TERMINALS="${TERMINALS:-kitty wezterm ghostty foot xterm}"
HERE=0
LABEL="${LABEL:-}"

while [ $# -gt 0 ]; do
  case "$1" in
    --duration)  DURATION="$2"; shift 2 ;;
    --client)    CLIENT="$2"; shift 2 ;;
    --termway)   TERMWAY_BIN="$2"; shift 2 ;;
    --out)       OUT_DIR="$2"; shift 2 ;;
    --terminals) TERMINALS="$2"; shift 2 ;;
    --here)      HERE=1; shift ;;
    --label)     LABEL="$2"; shift 2 ;;
    -h|--help)   sed -n '2,20p' "$0"; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
if [ -z "$TERMWAY_BIN" ]; then
  if [ -x "$ROOT/target/release/termway" ]; then
    TERMWAY_BIN="$ROOT/target/release/termway"
  elif command -v termway >/dev/null 2>&1; then
    TERMWAY_BIN="$(command -v termway)"
  else
    echo "termway binary not found; run 'cargo build --release' or pass --termway PATH" >&2
    exit 1
  fi
fi

if [ "$HERE" -eq 0 ] && [ -z "${WAYLAND_DISPLAY:-}${DISPLAY:-}" ]; then
  echo "No graphical session (WAYLAND_DISPLAY/DISPLAY unset); terminal emulators cannot be launched." >&2
  echo "Use --here to measure the terminal you are currently in (works over SSH)." >&2
  exit 1
fi

# A client that keeps repainting: prefer glxgears, then a GTK/X11 animation, then xeyes.
if [ -z "$CLIENT" ]; then
  for c in "glxgears" "gtk3-demo" "xeyes"; do
    if command -v "${c%% *}" >/dev/null 2>&1; then CLIENT="$c"; break; fi
  done
fi
if [ -z "$CLIENT" ]; then
  echo "No animated GUI client found (glxgears/xeyes/...); pass --client CMD" >&2
  exit 1
fi

# Inside the repository results go to target/; a copied script (e.g. in /tmp) uses the cwd.
if [ -z "$OUT_DIR" ]; then
  if [ -f "$ROOT/Cargo.toml" ]; then
    OUT_DIR="$ROOT/target/bench-terminals/$(date +%Y%m%d-%H%M%S)"
  else
    OUT_DIR="$PWD/termway-bench/$(date +%Y%m%d-%H%M%S)"
  fi
fi
mkdir -p "$OUT_DIR" || { echo "cannot create output directory: $OUT_DIR (use --out DIR)" >&2; exit 1; }
echo "termway : $TERMWAY_BIN"
echo "client  : $CLIENT"
echo "duration: ${DURATION}s per terminal"
echo "output  : $OUT_DIR"

# Command line that starts the given inner script inside terminal $1.
launch() {
  local term="$1" script="$2"
  case "$term" in
    kitty)   kitty sh "$script" ;;
    wezterm) wezterm start --always-new-process -- sh "$script" ;;
    ghostty) ghostty -e sh "$script" ;;
    foot)    foot sh "$script" ;;
    xterm)   xterm -ti vt340 -e sh "$script" ;;
    alacritty) alacritty -e sh "$script" ;;
    *) return 127 ;;
  esac
}

ran=0

if [ "$HERE" -eq 1 ]; then
  if [ ! -t 1 ]; then
    echo "--here must run in an interactive terminal (stdout is not a TTY)." >&2
    exit 1
  fi
  LABEL="${LABEL:-${TERM_PROGRAM:-${TERM:-here}}}"
  LABEL="$(printf '%s' "$LABEL" | tr -c 'A-Za-z0-9._-' '_')"
  profile_json="$OUT_DIR/$LABEL.json"
  echo "- $LABEL: running in the current terminal ..."
  TERMWAY_PROFILE_FILE="$profile_json" timeout --foreground -s TERM "$DURATION" "$TERMWAY_BIN" --profile -- $CLIENT 2>"$OUT_DIR/$LABEL.log"
  if [ -s "$profile_json" ]; then ran=1; else echo "  no profile written (see $OUT_DIR/$LABEL.log)"; fi
  TERMINALS=""
fi

for term in $TERMINALS; do
  if ! command -v "$term" >/dev/null 2>&1; then
    echo "- $term: not installed, skipped"
    continue
  fi
  profile_json="$OUT_DIR/$term.json"
  done_flag="$OUT_DIR/$term.done"
  inner="$OUT_DIR/$term.inner.sh"
  rm -f "$profile_json" "$done_flag"

  cat > "$inner" <<EOF
#!/bin/sh
export TERMWAY_PROFILE_FILE='$profile_json'
timeout --foreground -s TERM $DURATION '$TERMWAY_BIN' --profile -- $CLIENT 2>'$OUT_DIR/$term.log'
touch '$done_flag'
EOF

  echo "- $term: running ..."
  launch "$term" "$inner" >/dev/null 2>&1 &
  pid=$!

  waited=0
  limit=$((DURATION + 30))
  while [ ! -e "$done_flag" ] && [ "$waited" -lt "$limit" ]; do
    sleep 1
    waited=$((waited + 1))
  done
  kill "$pid" >/dev/null 2>&1 || true
  wait "$pid" >/dev/null 2>&1 || true

  if [ -s "$profile_json" ]; then
    ran=$((ran + 1))
  else
    echo "  $term: no profile written (see $OUT_DIR/$term.log)"
  fi
done

if [ "$ran" -eq 0 ]; then
  echo "No terminal produced a profile." >&2
  exit 1
fi

# Aggregate into a comparison table (and summary.json).
python3 - "$OUT_DIR" <<'PY'
import json, os, sys
out = sys.argv[1]
rows = {}
for name in sorted(os.listdir(out)):
    if name.endswith(".json") and name != "summary.json":
        try:
            with open(os.path.join(out, name)) as f:
                rows[name[:-5]] = json.load(f)
        except Exception as e:
            print(f"  {name}: unreadable ({e})")
cols = [
    ("render_frames", "frames", "{:.0f}"),
    ("frames_dropped", "dropped", "{:.0f}"),
    ("avg_encode_ms", "enc avg", "{:.2f}"),
    ("p99_encode_ms", "enc p99", "{:.2f}"),
    ("avg_write_ms", "wr avg", "{:.2f}"),
    ("p99_write_ms", "wr p99", "{:.2f}"),
    ("total_encode_stall_us", "stall us", "{:.0f}"),
    ("kb_per_sec", "KB/s", "{:.0f}"),
]
print()
print("{:<10}".format("terminal") + "".join(f" | {c[1]:>9}" for c in cols))
print("-" * (10 + 12 * len(cols)))
for term, d in rows.items():
    print("{:<10}".format(term) + "".join(" | " + format(c[2].format(d.get(c[0], 0)), ">9") for c in cols))
with open(os.path.join(out, "summary.json"), "w") as f:
    json.dump(rows, f, indent=2)
print(f"\nsummary: {os.path.join(out, 'summary.json')}")
PY
