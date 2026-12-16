#!/usr/bin/env bash
# Febeco C-2 thin-fork: sync args.gn -> gn gen -> autoninja.
#
# Usage: build-chromium.sh [--src DIR] [--out out/FebecoRelease] [-j N]
#                          [--target chrome] [--no-patches] [--sync-only]
#                          [--dry-run] [-h]
#   --src DIR      Chromium src (default: $FEBECO_CHROMIUM_ROOT/src or
#                  $HOME/nvme-builds/chromium-febeco/src)
#   --out DIR      output dir relative to src (default out/FebecoRelease)
#   -j N           ninja jobs (default: $FEBECO_JOBS or 24 of 28 threads)
#   --target T     ninja target (default: chrome; repeatable)
#   --no-patches   do not run apply-patches.sh first (default: apply, idempotent)
#   --sync-only    only sync args.gn into the out dir, then stop
#   --dry-run      print the commands without running them
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FORK_DIR="$(dirname "$HERE")"
ROOT="${FEBECO_CHROMIUM_ROOT:-$HOME/nvme-builds/chromium-febeco}"
SRC="$ROOT/src"
OUT="out/FebecoRelease"
JOBS="${FEBECO_JOBS:-24}"
TARGETS=()
PATCHES=1
SYNC_ONLY=0
DRY=0
ARGS_GN="$FORK_DIR/args.gn"

usage() { sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'; }
while [[ $# -gt 0 ]]; do
  case "$1" in
    --src) SRC="${2:?}"; shift 2 ;;
    --out) OUT="${2:?}"; shift 2 ;;
    -j) JOBS="${2:?}"; shift 2 ;;
    -j*) JOBS="${1#-j}"; shift ;;
    --target) TARGETS+=("${2:?}"); shift 2 ;;
    --no-patches) PATCHES=0; shift ;;
    --sync-only) SYNC_ONLY=1; shift ;;
    --dry-run) DRY=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done
(( ${#TARGETS[@]} )) || TARGETS=(chrome)
[[ "$JOBS" =~ ^[1-9][0-9]*$ ]] || { echo "invalid -j: $JOBS" >&2; exit 2; }

log() { printf '[build] %s\n' "$*"; }
run() { log "+ $*"; (( DRY )) || "$@"; }
die() { printf '[build] ERROR: %s\n' "$*" >&2; exit 1; }

[[ -f "$ARGS_GN" ]] || die "args.gn not found: $ARGS_GN"
[[ -d "$SRC" ]] || die "Chromium src not found: $SRC (run bootstrap-chromium.sh)"
SRC="$(cd "$SRC" && pwd)"
case "$SRC" in /data|/data/*|/media/*) die "refusing to build on the HDD tier: $SRC" ;; esac
OUT_ABS="$SRC/$OUT"

# --- 1. args.gn sync ---------------------------------------------------------
if [[ -f "$OUT_ABS/args.gn" ]] && cmp -s "$ARGS_GN" "$OUT_ABS/args.gn"; then
  log "args.gn up to date: $OUT_ABS/args.gn"
else
  run mkdir -p "$OUT_ABS"
  run cp "$ARGS_GN" "$OUT_ABS/args.gn"
  log "args.gn synced from $ARGS_GN"
fi
(( SYNC_ONLY )) && { log "done (--sync-only)"; exit 0; }

# --- 2. patches (idempotent) -------------------------------------------------
if (( PATCHES )); then
  run "$HERE/apply-patches.sh" --src "$SRC"
fi

# --- 3. gn gen + autoninja ---------------------------------------------------
DT="$ROOT/depot_tools"
[[ -d "$DT" ]] && export PATH="$DT:$PATH"
export DEPOT_TOOLS_METRICS=0
if (( ! DRY )); then
  command -v gn >/dev/null || die "gn not found; run bootstrap-chromium.sh (depot_tools)"
  command -v autoninja >/dev/null || die "autoninja not found; run bootstrap-chromium.sh (depot_tools)"
fi
cd "$SRC"
run gn gen "$OUT"
start=$SECONDS
run autoninja -j "$JOBS" -C "$OUT" "${TARGETS[@]}"
log "build finished in $((SECONDS - start)) s -> $OUT_ABS/${TARGETS[0]}"
