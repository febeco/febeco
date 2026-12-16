#!/usr/bin/env bash
# Febeco C-2 thin-fork: read-only host readiness check for a Chromium build.
#
# Never runs sudo, never installs anything. Prints PASS/WARN/FAIL per item and,
# for anything missing, the exact one-time command to fix it.
#
# Usage: check-host-prereqs.sh [--root DIR] [--bootstrap-only] [--no-fail] [-h]
#   --root DIR        NVMe Chromium root (default: $FEBECO_CHROMIUM_ROOT or
#                     $HOME/nvme-builds/chromium-febeco)
#   --bootstrap-only  Only check what bootstrap-chromium.sh needs (skip the
#                     Ubuntu build-dependency packages)
#   --no-fail         Always exit 0 (report only)
# Exit: 0 = no FAIL items, 1 = at least one FAIL item, 2 = usage error.
set -uo pipefail

ROOT="${FEBECO_CHROMIUM_ROOT:-$HOME/nvme-builds/chromium-febeco}"
BOOTSTRAP_ONLY=0
NO_FAIL=0
MIN_FREE_GB=200        # src + out/FebecoRelease ~120-180 GB, plus headroom
REC_FREE_GB=300
MIN_RAM_GB=16
REC_RAM_GB=64
MIN_THREADS=8
BUILD_JOBS="${FEBECO_JOBS:-24}"

usage() { sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'; }

while [[ $# -gt 0 ]]; do
  case "$1" in
    --root) ROOT="${2:?--root needs a value}"; shift 2 ;;
    --bootstrap-only) BOOTSTRAP_ONLY=1; shift ;;
    --no-fail) NO_FAIL=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done

PASS=0; WARN=0; FAIL=0
declare -a FIXES=()
pass() { PASS=$((PASS + 1)); printf '  [PASS] %s\n' "$*"; }
warn() { WARN=$((WARN + 1)); printf '  [WARN] %s\n' "$*"; }
fail() { FAIL=$((FAIL + 1)); printf '  [FAIL] %s\n' "$*"; }
fix()  { FIXES+=("$*"); }

echo "== Febeco Chromium host pre-check (read-only, no sudo) =="
echo "   root: $ROOT"

# --- OS ----------------------------------------------------------------------
echo "-- OS"
if [[ -r /etc/os-release ]]; then
  # shellcheck disable=SC1091
  . /etc/os-release
  if [[ "${ID:-}" == "ubuntu" && "${VERSION_ID:-}" =~ ^(22\.04|24\.04)$ ]]; then
    pass "$PRETTY_NAME (supported by install-build-deps.sh)"
  else
    warn "${PRETTY_NAME:-unknown} (Chromium officially targets Ubuntu 22.04/24.04 build hosts)"
  fi
else
  warn "cannot read /etc/os-release"
fi
[[ "$(uname -m)" == "x86_64" ]] && pass "arch x86_64" || fail "arch $(uname -m) (x86_64 required)"

# --- NVMe free space ---------------------------------------------------------
echo "-- Storage"
probe="$ROOT"
while [[ ! -e "$probe" && "$probe" != "/" ]]; do probe="$(dirname "$probe")"; done
free_gb="$(df -P -BG "$probe" 2>/dev/null | awk 'NR==2 {gsub("G","",$4); print $4}')"
if [[ -z "$free_gb" ]]; then
  fail "cannot determine free space for $probe"
elif (( free_gb >= REC_FREE_GB )); then
  pass "free space ${free_gb} GB on $probe (>= ${REC_FREE_GB} GB recommended)"
elif (( free_gb >= MIN_FREE_GB )); then
  warn "free space ${free_gb} GB on $probe (min ${MIN_FREE_GB}, recommended ${REC_FREE_GB})"
else
  fail "free space ${free_gb} GB on $probe (< ${MIN_FREE_GB} GB minimum)"
fi
case "$(readlink -f "$probe")" in
  /data|/data/*|/media/*) fail "$probe resolves to an HDD/removable path; use $HOME/nvme-builds (or set FEBECO_CHROMIUM_ROOT)" ;;
esac
dev="$(df -P "$probe" 2>/dev/null | awk 'NR==2 {print $1}')"
pk=""
if [[ "$dev" == /dev/* ]] && command -v lsblk >/dev/null 2>&1; then
  pk="$(lsblk -no PKNAME "$dev" 2>/dev/null | head -n1)"
  rota="$(lsblk -dno ROTA "/dev/${pk:-$(basename "$dev")}" 2>/dev/null | tr -d ' ')"
  case "$rota" in
    0) pass "$dev is non-rotational (ROTA=0, NVMe/SSD)" ;;
    1) fail "$dev is rotational (ROTA=1); Chromium builds must run on NVMe" ;;
    *) warn "could not read ROTA for $dev" ;;
  esac
else
  warn "could not map $probe to a block device (${dev:-unknown})"
fi

# --- RAM / CPU ---------------------------------------------------------------
echo "-- RAM / CPU"
ram_gb="$(awk '/^MemTotal:/ {printf "%d", $2/1024/1024}' /proc/meminfo)"
if (( ram_gb >= REC_RAM_GB )); then pass "RAM ${ram_gb} GiB (>= ${REC_RAM_GB} GiB; ThinLTO concurrent_links=4 OK)"
elif (( ram_gb >= MIN_RAM_GB )); then warn "RAM ${ram_gb} GiB (lower concurrent_links in args.gn to 1-2)"
else fail "RAM ${ram_gb} GiB (< ${MIN_RAM_GB} GiB)"; fi
threads="$(nproc 2>/dev/null || echo 0)"
if (( threads >= BUILD_JOBS + 2 )); then pass "CPU threads ${threads} (autoninja -j ${BUILD_JOBS} leaves headroom)"
elif (( threads >= MIN_THREADS )); then warn "CPU threads ${threads}; use FEBECO_JOBS=$((threads > 2 ? threads - 2 : 1)) for build-chromium.sh"
else fail "CPU threads ${threads} (< ${MIN_THREADS})"; fi

# --- Core tools --------------------------------------------------------------
echo "-- Core tools"
declare -a APT_MISSING=()
need_tool() { # tool apt_pkg
  if command -v "$1" >/dev/null 2>&1; then pass "$1: $(command -v "$1")"
  else fail "$1 not found"; APT_MISSING+=("$2"); fi
}
need_tool git git
need_tool python3 python3
need_tool curl curl
need_tool lsb_release lsb-release
need_tool xz xz-utils
if command -v git >/dev/null 2>&1; then
  gv="$(git --version | awk '{print $3}')"
  if printf '2.25\n%s\n' "$gv" | sort -V -C; then pass "git $gv (>= 2.25)"; else fail "git $gv (< 2.25)"; fi
fi
if command -v python3 >/dev/null 2>&1; then
  pv="$(python3 -c 'import sys; print("%d.%d" % sys.version_info[:2])')"
  if printf '3.9\n%s\n' "$pv" | sort -V -C; then pass "python3 $pv (>= 3.9)"; else fail "python3 $pv (< 3.9)"; fi
fi

# clang/lld/ninja/gn: Chromium downloads its own pinned toolchain during
# `gclient runhooks` (third_party/llvm-build) and depot_tools ships ninja/gn
# wrappers, so system copies are optional.
DT="$ROOT/depot_tools"
for t in clang ld.lld; do
  if [[ -x "$ROOT/src/third_party/llvm-build/Release+Asserts/bin/$t" ]]; then
    pass "$t: bundled Chromium toolchain"
  elif command -v "$t" >/dev/null 2>&1; then
    pass "$t: $(command -v "$t") (system; Chromium still uses its bundled toolchain)"
  else
    warn "$t: not installed yet (OK: fetched into src/third_party/llvm-build by gclient runhooks)"
  fi
done
if [[ -x "$DT/ninja" ]] || command -v ninja >/dev/null 2>&1; then
  pass "ninja: $( [[ -x "$DT/ninja" ]] && echo "$DT/ninja" || command -v ninja)"
else
  warn "ninja: not found (provided by depot_tools after bootstrap)"
fi

# --- depot_tools -------------------------------------------------------------
echo "-- depot_tools"
if [[ -d "$DT/.git" ]]; then
  pass "depot_tools checkout: $DT ($(git -C "$DT" log -1 --format='%h %cs' 2>/dev/null))"
  for t in gclient fetch gn autoninja; do
    [[ -x "$DT/$t" ]] && pass "depot_tools/$t present" || fail "depot_tools/$t missing (broken checkout?)"
  done
  if [[ -x "$DT/python3_bin_reldir.txt" || -f "$DT/python3_bin_reldir.txt" ]]; then
    pass "depot_tools bootstrapped (python3_bin_reldir.txt present)"
  else
    warn "depot_tools not bootstrapped yet; run: $DT/ensure_bootstrap"
  fi
  case ":$PATH:" in
    *":$DT:"*) pass "depot_tools on PATH" ;;
    *) warn "depot_tools not on PATH (scripts add it automatically); for shells: export PATH=\"$DT:\$PATH\"" ;;
  esac
else
  fail "depot_tools not found at $DT"
  fix "$(dirname "$0")/bootstrap-chromium.sh --depot-tools-only   # clones into $DT (no sudo)"
fi

if [[ -d "$ROOT/src/.git" ]]; then
  pass "Chromium src checkout: $ROOT/src ($(git -C "$ROOT/src" describe --tags --always 2>/dev/null))"
else
  warn "Chromium src not fetched yet ($ROOT/src); run bootstrap-chromium.sh (~50 GB download)"
fi

# --- Ubuntu build dependency packages (subset of install-build-deps.sh) ------
if (( BOOTSTRAP_ONLY == 0 )); then
  echo "-- Ubuntu build-dependency packages"
  BUILD_PKGS=(
    build-essential bison flex gperf pkg-config ninja-build
    libasound2-dev libatk1.0-dev libatspi2.0-dev libcups2-dev libcurl4-openssl-dev
    libdbus-1-dev libdrm-dev libgbm-dev libglib2.0-dev libgtk-3-dev libkrb5-dev
    libnss3-dev libpango1.0-dev libpci-dev libpulse-dev libva-dev libxcomposite-dev
    libxdamage-dev libxkbcommon-dev libxrandr-dev libxshmfence-dev libxss-dev
    uuid-dev
  )
  if command -v dpkg-query >/dev/null 2>&1; then
    missing_pkgs=()
    for p in "${BUILD_PKGS[@]}"; do
      st="$(dpkg-query -W -f='${db:Status-Status}' "$p" 2>/dev/null || true)"
      [[ "$st" == "installed" ]] || missing_pkgs+=("$p")
    done
    if (( ${#missing_pkgs[@]} == 0 )); then
      pass "all ${#BUILD_PKGS[@]} key build packages installed"
    else
      fail "${#missing_pkgs[@]}/${#BUILD_PKGS[@]} build packages missing: ${missing_pkgs[*]}"
      APT_MISSING+=("${missing_pkgs[@]}")
    fi
  else
    warn "dpkg-query not available; cannot check build packages"
  fi
fi

# sudo status is informational only: we never call sudo here.
if sudo -n true 2>/dev/null; then
  echo "   note: non-interactive sudo is available (still not used by this script)"
else
  echo "   note: non-interactive sudo disabled; install commands below must be run once by a human"
fi

if (( ${#APT_MISSING[@]} > 0 )); then
  fix "sudo apt-get update && sudo apt-get install -y ${APT_MISSING[*]}"
fi
if (( BOOTSTRAP_ONLY == 0 )); then
  fix "after fetch (full dependency set): sudo $ROOT/src/build/install-build-deps.sh --no-prompt --no-arm --no-chromeos-fonts"
fi

echo "== Summary: PASS=$PASS WARN=$WARN FAIL=$FAIL =="
if (( FAIL > 0 || ${#FIXES[@]} > 0 )); then
  echo "-- One-time fix commands (run manually; this script never uses sudo):"
  for f in "${FIXES[@]}"; do echo "   $f"; done
fi
if (( FAIL > 0 )); then
  echo "RESULT: NOT READY"
  (( NO_FAIL )) && exit 0
  exit 1
fi
echo "RESULT: READY"
exit 0
