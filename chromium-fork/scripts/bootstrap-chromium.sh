#!/usr/bin/env bash
# Febeco C-2 thin-fork: bootstrap depot_tools + a pinned Chromium stable tag on
# NVMe. Idempotent: every step is skipped when its result already exists.
# Never uses sudo; Ubuntu build deps are only printed as an instruction.
#
# Usage: bootstrap-chromium.sh [--root DIR] [--tag X.Y.Z.W] [--depot-tools-only]
#                              [--update-depot-tools] [--dry-run] [-h]
#   --root DIR            default: $FEBECO_CHROMIUM_ROOT or
#                         $HOME/nvme-builds/chromium-febeco
#   --tag TAG             Chromium stable tag (default: $CHROMIUM_TAG, else the
#                         current Linux Stable version from chromiumdash)
#   --depot-tools-only    Stop after cloning/bootstrapping depot_tools
#   --update-depot-tools  git pull an existing depot_tools checkout
#   --dry-run             Print the steps without changing anything
set -euo pipefail

ROOT="${FEBECO_CHROMIUM_ROOT:-$HOME/nvme-builds/chromium-febeco}"
TAG="${CHROMIUM_TAG:-}"
DT_ONLY=0
DT_UPDATE=0
DRY=0
MIN_FREE_GB=200
DT_URL="https://chromium.googlesource.com/chromium/tools/depot_tools.git"
DASH_URL="https://chromiumdash.appspot.com/fetch_releases?channel=Stable&platform=Linux&num=1"

usage() { sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'; }
while [[ $# -gt 0 ]]; do
  case "$1" in
    --root) ROOT="${2:?}"; shift 2 ;;
    --tag) TAG="${2:?}"; shift 2 ;;
    --depot-tools-only) DT_ONLY=1; shift ;;
    --update-depot-tools) DT_UPDATE=1; shift ;;
    --dry-run) DRY=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done

log() { printf '[bootstrap] %s\n' "$*"; }
run() { log "+ $*"; (( DRY )) || "$@"; }
die() { printf '[bootstrap] ERROR: %s\n' "$*" >&2; exit 1; }

# Never block on credential/sudo prompts.
export GIT_TERMINAL_PROMPT=0
export DEPOT_TOOLS_METRICS=0
case "$(readlink -m "$ROOT")" in
  /data|/data/*|/media/*) die "$ROOT is on the HDD tier; use $HOME/nvme-builds (or set FEBECO_CHROMIUM_ROOT)" ;;
esac

DT="$ROOT/depot_tools"
run mkdir -p "$ROOT"

# --- 1. depot_tools ----------------------------------------------------------
if [[ -d "$DT/.git" ]]; then
  log "depot_tools already present: $DT (skip clone)"
  (( DT_UPDATE )) && run git -C "$DT" pull --ff-only
else
  run git clone --depth=1 "$DT_URL" "$DT"
fi
export PATH="$DT:$PATH"
if [[ -f "$DT/python3_bin_reldir.txt" ]]; then
  log "depot_tools already bootstrapped (skip ensure_bootstrap)"
else
  # Downloads the pinned CIPD client + python/git bundles; no sudo needed.
  run "$DT/ensure_bootstrap"
fi
if (( DT_ONLY )); then
  log "done (--depot-tools-only). export PATH=\"$DT:\$PATH\""
  exit 0
fi

# --- 2. Resolve the stable tag -----------------------------------------------
if [[ -z "$TAG" ]]; then
  TAG="$(curl -fsSL --max-time 20 "$DASH_URL" \
         | python3 -c 'import json,sys; print(json.load(sys.stdin)[0]["version"])')" \
    || die "cannot resolve Chromium stable version; pass --tag X.Y.Z.W"
fi
[[ "$TAG" =~ ^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "invalid Chromium tag: $TAG"
log "Chromium stable tag: $TAG"
STAMP="$ROOT/.febeco-bootstrap-$TAG.stamp"
if [[ -f "$STAMP" && -d "$ROOT/src/.git" ]]; then
  log "already bootstrapped at $TAG ($STAMP); nothing to do"
  exit 0
fi

# --- 3. Fetch Chromium (one-time ~50 GB) -------------------------------------
probe="$ROOT"; [[ -d "$probe" ]] || probe="$(dirname "$ROOT")"
free_gb="$(df -P -BG "$probe" | awk 'NR==2 {gsub("G","",$4); print $4}')"
if [[ ! -d "$ROOT/src/.git" ]]; then
  (( free_gb >= MIN_FREE_GB )) || die "only ${free_gb} GB free on $probe (< ${MIN_FREE_GB} GB)"
  if (( DRY )); then
    log "+ (cd $ROOT && fetch --nohooks --no-history chromium)"
  else
    (cd "$ROOT" && fetch --nohooks --no-history chromium)
  fi
else
  log "Chromium src already fetched: $ROOT/src (skip fetch)"
fi

# --- 4. Pin to the stable tag and sync ---------------------------------------
cur=""
[[ -d "$ROOT/src/.git" ]] && cur="$(git -C "$ROOT/src" describe --tags --exact-match 2>/dev/null || true)"
if [[ "$cur" == "$TAG" ]]; then
  log "src already at tag $TAG (skip checkout)"
else
  run git -C "$ROOT/src" fetch --depth=1 origin "+refs/tags/$TAG:refs/tags/$TAG"
  run git -C "$ROOT/src" checkout -B "febeco-$TAG" "refs/tags/$TAG"
fi
if (( DRY )); then
  log "+ (cd $ROOT && gclient sync -D --no-history --with_tags --revision src@refs/tags/$TAG && gclient runhooks)"
else
  (cd "$ROOT" && gclient sync -D --no-history --with_tags --revision "src@refs/tags/$TAG" && gclient runhooks)
  date -u +%FT%TZ > "$STAMP"
fi

log "bootstrap complete at $TAG"
log "one-time system deps (needs sudo, run manually):"
log "  sudo $ROOT/src/build/install-build-deps.sh --no-prompt --no-arm --no-chromeos-fonts"
log "next: $(dirname "$0")/apply-patches.sh && $(dirname "$0")/build-chromium.sh"
