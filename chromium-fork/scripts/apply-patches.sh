#!/usr/bin/env bash
# Febeco C-2 thin-fork: apply patches/series onto a Chromium src tree in order.
#
# Usage: apply-patches.sh [--src DIR] [--series FILE] [--check] [--reverse] [-h]
#   --src DIR      Chromium src (default: $FEBECO_CHROMIUM_ROOT/src or
#                  $HOME/nvme-builds/chromium-febeco/src)
#   --series FILE  default: <chromium-fork>/patches/series
#   --check        Dry run: report what would apply / is already applied, change
#                  nothing (exit 1 if any patch would conflict)
#   --reverse      Un-apply the series (last patch first)
#
# Idempotent: the series is treated as a stack. The number of patches already
# applied (a prefix of the series) is detected by reverse-walking the series on
# a shadow copy of the touched files, so re-running is a no-op. If a patch fails
# mid-run, patches changed during this run are rolled back so the tree is left
# exactly as it was.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FORK_DIR="$(dirname "$HERE")"
SRC="${FEBECO_CHROMIUM_ROOT:-$HOME/nvme-builds/chromium-febeco}/src"
SERIES="$FORK_DIR/patches/series"
CHECK=0
REVERSE=0

usage() { sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'; }
while [[ $# -gt 0 ]]; do
  case "$1" in
    --src) SRC="${2:?}"; shift 2 ;;
    --series) SERIES="${2:?}"; shift 2 ;;
    --check|--dry-run) CHECK=1; shift ;;
    --reverse) REVERSE=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done

log() { printf '[patches] %s\n' "$*"; }
die() { printf '[patches] ERROR: %s\n' "$*" >&2; exit 1; }

[[ -d "$SRC" ]] || die "Chromium src not found: $SRC"
[[ -f "$SERIES" ]] || die "series file not found: $SERIES"
PATCH_DIR="$(cd "$(dirname "$SERIES")" && pwd)"
SRC="$(cd "$SRC" && pwd)"

mapfile -t PATCHES < <(sed -e 's/#.*//' -e 's/[[:space:]]*$//' -e '/^$/d' "$SERIES")
(( ${#PATCHES[@]} > 0 )) || die "series is empty: $SERIES"
for p in "${PATCHES[@]}"; do
  [[ -f "$PATCH_DIR/$p" ]] || die "series entry missing on disk: $p"
done
N=${#PATCHES[@]}

# git apply is strict (no fuzz) and works both inside the Chromium git repo and
# in plain directories. gapply DIR ARGS... runs from DIR so paths resolve there.
gapply() { local d="$1"; shift; (cd "$d" && git apply --whitespace=nowarn "$@"); }

# Shadow copy of only the files the series touches (cheap on a full Chromium
# tree). Used to detect the applied prefix and for --check simulation.
SHADOW="$(mktemp -d "${TMPDIR:-/tmp}/febeco-patches.XXXXXX")"
trap 'rm -rf "$SHADOW"' EXIT
make_shadow() {
  rm -rf "$SHADOW"; mkdir -p "$SHADOW"
  local p rel
  for p in "${PATCHES[@]}"; do
    sed -n -e 's#^--- a/##p' -e 's#^+++ b/##p' "$PATCH_DIR/$p"
  done | sort -u | while IFS= read -r rel; do
    if [[ -f "$SRC/$rel" ]]; then
      mkdir -p "$SHADOW/$(dirname "$rel")"
      cp -p "$SRC/$rel" "$SHADOW/$rel"
    fi
  done
}
make_shadow

# Detect K = number of series patches currently applied. Walk from the top of
# the stack: unapplied tail patches fail the reverse check; once one reverses
# cleanly, every patch below it must reverse cleanly too.
K=0
for ((i = N - 1; i >= 0; i--)); do
  f="$PATCH_DIR/${PATCHES[i]}"
  if gapply "$SHADOW" --check -R "$f" 2>/dev/null; then
    if (( K == 0 )); then K=$((i + 1)); fi
    gapply "$SHADOW" -R "$f"
  elif (( K > 0 )); then
    die "inconsistent tree: ${PATCHES[i]} is not applied but a later patch is (${PATCHES[K-1]}). Restore pristine upstream files."
  fi
done
# SHADOW now holds the pristine touched files; reset it to the real state for
# the --check simulation below.
make_shadow

# Work list: forward = PATCHES[K..N-1]; reverse = PATCHES[K-1..0].
declare -a TODO=()
if (( REVERSE )); then
  for ((i = K - 1; i >= 0; i--)); do TODO+=("${PATCHES[i]}"); done
  dir_args=(-R); undo_args=()
  verb_do="revert"; verb_done="reverted"; skipped=$((N - K)); skip_msg="not applied"
else
  for ((i = K; i < N; i++)); do TODO+=("${PATCHES[i]}"); done
  dir_args=(); undo_args=(-R)
  verb_do="apply"; verb_done="applied"; skipped=$K; skip_msg="already applied"
fi

TARGET="$SRC"
(( CHECK )) && TARGET="$SHADOW"
mode="apply"; (( REVERSE )) && mode="reverse"; (( CHECK )) && mode="$mode --check (dry run on shadow copy)"
log "src=$SRC series=$SERIES ($N patches, $K applied, $mode)"
if (( REVERSE )); then
  for ((i = N - 1; i >= K; i--)); do log "skip ($skip_msg): ${PATCHES[i]}"; done
else
  for ((i = 0; i < K; i++)); do log "skip ($skip_msg): ${PATCHES[i]}"; done
fi

declare -a DONE=()
rollback() {
  local k
  for ((k = ${#DONE[@]} - 1; k >= 0; k--)); do
    log "rollback: ${DONE[k]}"
    gapply "$TARGET" "${undo_args[@]}" "$PATCH_DIR/${DONE[k]}" \
      || log "rollback FAILED for ${DONE[k]} (inspect $TARGET)"
  done
}

changed=0; conflicts=0
for p in "${TODO[@]}"; do
  f="$PATCH_DIR/$p"
  if gapply "$TARGET" --check "${dir_args[@]}" "$f" 2>/dev/null; then
    gapply "$TARGET" "${dir_args[@]}" "$f"
    DONE+=("$p"); changed=$((changed + 1))
    if (( CHECK )); then log "would $verb_do: $p"; else log "$verb_done: $p"; fi
  else
    conflicts=$((conflicts + 1))
    log "CONFLICT: $p"
    gapply "$TARGET" --check "${dir_args[@]}" "$f" 2>&1 | sed 's/^/[patches]   /' || true
    if (( ! CHECK )); then
      rollback
      die "$p does not $verb_do cleanly on $SRC; tree restored. Refresh the patch for this Chromium tag."
    fi
    break
  fi
done

if (( CHECK )); then
  log "summary (dry run, $SRC untouched): would_change=$changed skipped=$skipped conflicts=$conflicts"
else
  log "summary: changed=$changed skipped=$skipped conflicts=$conflicts"
fi
(( conflicts == 0 )) || exit 1
