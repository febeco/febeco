#!/usr/bin/env bash
# Febeco Browser — Release Manifest SHA-256 Generator & Verifier
#
# Usage:
#   verify-release-manifest.sh [--out FILE] [--root DIR] [--verify FILE] [-h|--help]
#
# Generates and verifies SHA-256 hashes for the 8 core release-critical files:
#   - Cargo.toml
#   - Cargo.lock
#   - extension/manifest.json
#   - chromium-fork/args.gn
#   - chromium-fork/patches/series
#   - site/migrations/0001_waitlist.sql
#   - gongbang/Dockerfile
#   - .gitea/workflows/ci.yml
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
OUT_FILE=""
VERIFY_FILE=""

MANIFEST_FILES=(
  "Cargo.toml"
  "Cargo.lock"
  "extension/manifest.json"
  "chromium-fork/args.gn"
  "chromium-fork/patches/series"
  "site/migrations/0001_waitlist.sql"
  "gongbang/Dockerfile"
  ".gitea/workflows/ci.yml"
)

usage() {
  sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --out)
      OUT_FILE="${2:?--out requires a file path}"
      shift 2
      ;;
    --root)
      REPO_ROOT="${2:?--root requires a directory path}"
      shift 2
      ;;
    --verify)
      VERIFY_FILE="${2:?--verify requires a manifest file path}"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if ! command -v sha256sum >/dev/null 2>&1; then
  echo "error: sha256sum not found in PATH" >&2
  exit 1
fi

if [[ ! -d "$REPO_ROOT" ]]; then
  echo "error: repo root does not exist: $REPO_ROOT" >&2
  exit 1
fi
REPO_ROOT="$(cd "$REPO_ROOT" && pwd)"

if [[ -n "$VERIFY_FILE" ]]; then
  if [[ ! -f "$VERIFY_FILE" ]]; then
    echo "error: manifest file not found: $VERIFY_FILE" >&2
    exit 1
  fi
  ABS_VERIFY="$(cd "$(dirname "$VERIFY_FILE")" && pwd)/$(basename "$VERIFY_FILE")"
  (cd "$REPO_ROOT" && sha256sum -c --strict "$ABS_VERIFY")
  echo "RELEASE_MANIFEST_VERIFIED: $ABS_VERIFY"
  exit 0
fi

# Ensure every required release file exists and is non-empty
missing=0
for rel in "${MANIFEST_FILES[@]}"; do
  if [[ ! -f "$REPO_ROOT/$rel" || ! -s "$REPO_ROOT/$rel" ]]; then
    echo "error: required manifest file missing or empty: $REPO_ROOT/$rel" >&2
    missing=$((missing + 1))
  fi
done
if (( missing > 0 )); then
  echo "error: $missing/${#MANIFEST_FILES[@]} required manifest files missing or empty" >&2
  exit 1
fi

TMP_MANIFEST="$(mktemp "${TMPDIR:-/tmp}/febeco-sha256sums.XXXXXX")"
trap 'rm -f "$TMP_MANIFEST"' EXIT

(
  cd "$REPO_ROOT"
  sha256sum "${MANIFEST_FILES[@]}" > "$TMP_MANIFEST"
)

# Self-verify generated checksums strictly before emitting or persisting
(
  cd "$REPO_ROOT"
  sha256sum -c --strict --status "$TMP_MANIFEST"
)

LINE_COUNT="$(wc -l < "$TMP_MANIFEST" | tr -d ' ')"
if (( LINE_COUNT != ${#MANIFEST_FILES[@]} )); then
  echo "error: expected ${#MANIFEST_FILES[@]} checksum lines, got $LINE_COUNT" >&2
  exit 1
fi

if [[ -n "$OUT_FILE" ]]; then
  OUT_DIR="$(dirname "$OUT_FILE")"
  mkdir -p "$OUT_DIR"
  ABS_OUT="$(cd "$OUT_DIR" && pwd)/$(basename "$OUT_FILE")"
  cp "$TMP_MANIFEST" "$ABS_OUT"
  (
    cd "$REPO_ROOT"
    sha256sum -c --strict "$ABS_OUT"
  )
  echo "RELEASE_MANIFEST_VERIFIED: ${#MANIFEST_FILES[@]}/${#MANIFEST_FILES[@]} files -> $ABS_OUT"
else
  cat "$TMP_MANIFEST"
  echo "[verify-release-manifest] PASS: ${#MANIFEST_FILES[@]}/${#MANIFEST_FILES[@]} files verified" >&2
fi
