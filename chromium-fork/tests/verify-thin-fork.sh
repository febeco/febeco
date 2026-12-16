#!/usr/bin/env bash
# Febeco C-2 thin-fork self-test. No network, no sudo, no real Chromium needed.
#
#  1. bash -n + executable bit for every script
#  2. args.gn must carry the mandatory telemetry-free / media flags
#  3. patches/series integrity (entries exist, no orphans/dupes, ordered,
#     well-formed diffs, thin-fork budget <= 30 touched files)
#  4. apply-patches.sh against a mock Chromium tree in /tmp: --check dry run,
#     real apply, idempotent re-apply, content checks, conflict rollback,
#     --reverse back to a byte-identical tree, build-chromium.sh --sync-only
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FORK="$(dirname "$HERE")"
SCRIPTS="$FORK/scripts"
PATCHES="$FORK/patches"
FIXTURE="$HERE/fixtures/mock-chromium-src"
MAX_FILES=30

PASS=0; FAIL=0
ok()  { PASS=$((PASS + 1)); printf '  ok   %s\n' "$*"; }
bad() { FAIL=$((FAIL + 1)); printf '  FAIL %s\n' "$*"; }
check() { local d="$1"; shift; if "$@" >/dev/null 2>&1; then ok "$d"; else bad "$d"; fi; }
check_not() { local d="$1"; shift; if "$@" >/dev/null 2>&1; then bad "$d"; else ok "$d"; fi; }

TMP="$(mktemp -d /tmp/febeco-thin-fork-test.XXXXXX)"
trap 'rm -rf "$TMP"' EXIT
LOG="$TMP/log"

# --- 1. syntax / exec bits ---------------------------------------------------
echo "[1] script syntax"
for s in "$SCRIPTS"/*.sh "$HERE"/*.sh; do
  rel="${s#"$FORK"/}"
  check "bash -n $rel" bash -n "$s"
  check "executable $rel" test -x "$s"
done
for s in check-host-prereqs bootstrap-chromium apply-patches build-chromium; do
  check "$s.sh exists" test -f "$SCRIPTS/$s.sh"
  check "$s.sh --help" "$SCRIPTS/$s.sh" --help
done
# sudo may only appear in printed instructions or as the non-blocking probe
# `sudo -n true`; never as an executed command that could wait for a password.
sudo_exec() { grep -nE '^[[:space:]]*((run|if|!)[[:space:]]+)*sudo[[:space:]]' "$SCRIPTS"/*.sh | grep -vE 'sudo -n true'; }
check_not "no script executes a blocking sudo" sudo_exec

# --- 2. args.gn --------------------------------------------------------------
echo "[2] args.gn mandatory flags"
ARGS="$FORK/args.gn"
REQUIRED=(
  'is_official_build = true' 'is_debug = false' 'is_chrome_branded = false'
  'symbol_level = 0' 'use_thin_lto = true' 'use_lld = true'
  'use_official_google_api_keys = false' 'google_api_key = ""'
  'google_default_client_id = ""' 'google_default_client_secret = ""'
  'enable_reporting = false' 'enable_rlz = false' 'safe_browsing_mode = 0'
  'enable_hangout_services_extension = false' 'enable_remoting = false'
  'disable_fieldtrial_testing_config = true'
  'proprietary_codecs = true' 'ffmpeg_branding = "Chrome"'
  'enable_widevine = true' 'use_vaapi = true' 'enable_nacl = false'
  'target_cpu = "x64"'
)
for flag in "${REQUIRED[@]}"; do
  check "args.gn: $flag" grep -qxF "$flag" "$ARGS"
done
check_not "args.gn: no Google API key value" grep -qE '^google_api_key = "[^"]+' "$ARGS"
check_not "args.gn: no telemetry re-enabled" grep -qE '^(enable_rlz|enable_reporting|use_official_google_api_keys) = true' "$ARGS"
dupes="$(sed -n 's/^\([a-z_0-9]*\) = .*/\1/p' "$ARGS" | sort | uniq -d)"
[[ -z "$dupes" ]] && ok "args.gn: no duplicate keys" || bad "args.gn: duplicate keys: $dupes"

# --- 3. series integrity -----------------------------------------------------
echo "[3] patches/series integrity"
SERIES="$PATCHES/series"
check "series exists" test -s "$SERIES"
mapfile -t ENTRIES < <(sed -e 's/#.*//' -e 's/[[:space:]]*$//' -e '/^$/d' "$SERIES")
[[ ${#ENTRIES[@]} -ge 4 ]] && ok "series has ${#ENTRIES[@]} entries" || bad "series has ${#ENTRIES[@]} entries (< 4)"
dup="$(printf '%s\n' "${ENTRIES[@]}" | sort | uniq -d)"
[[ -z "$dup" ]] && ok "series: no duplicates" || bad "series duplicates: $dup"
sorted="$(printf '%s\n' "${ENTRIES[@]}" | sort | tr '\n' ' ')"
[[ "$sorted" == "$(printf '%s\n' "${ENTRIES[@]}" | tr '\n' ' ')" ]] && ok "series: numeric order" || bad "series not in numeric order"
for e in "${ENTRIES[@]}"; do
  check "series entry $e exists" test -f "$PATCHES/$e"
  [[ "$e" =~ ^[0-9]{4}-febeco-[a-z0-9-]+\.patch$ ]] && ok "name format $e" || bad "name format $e"
  check "$e is a git diff" grep -q '^diff --git a/' "$PATCHES/$e"
  check "$e has Subject" grep -q '^Subject: \[PATCH\]' "$PATCHES/$e"
  check "$e parses (git apply --numstat)" git apply --numstat "$PATCHES/$e"
done
for f in "$PATCHES"/*.patch; do
  b="$(basename "$f")"
  printf '%s\n' "${ENTRIES[@]}" | grep -qxF "$b" && ok "listed in series: $b" || bad "orphan patch not in series: $b"
done
touched="$(cat "$PATCHES"/*.patch | sed -n 's#^diff --git a/\([^ ]*\) b/.*#\1#p' | sort -u | wc -l)"
(( touched >= 1 && touched <= MAX_FILES )) && ok "thin-fork budget: $touched upstream files touched (<= $MAX_FILES)" \
  || bad "thin-fork budget: $touched files touched (> $MAX_FILES)"
for want in "0001-febeco-branding-strings.patch" "0002-febeco-profile-constants.patch" \
            "0003-febeco-telemetry-strip.patch" "0004-febeco-dual-pilot-hook.patch"; do
  check "required patch $want in series" grep -qxF "$want" "$SERIES"
done

# --- 4. mock Chromium tree ---------------------------------------------------
echo "[4] apply-patches.sh on mock Chromium tree ($TMP/src)"
MOCK="$TMP/src"
cp -a "$FIXTURE" "$MOCK"
tree_hash() { (cd "$1" && find . -type f -print0 | sort -z | xargs -0 sha256sum | sha256sum | cut -d' ' -f1); }
ORIG="$(tree_hash "$MOCK")"
APPLY="$SCRIPTS/apply-patches.sh"

check "--check passes on pristine tree" "$APPLY" --src "$MOCK" --check
"$APPLY" --src "$MOCK" --check >"$LOG" 2>&1
n_would="$(grep -c 'would apply' "$LOG")"
[[ "$n_would" == "${#ENTRIES[@]}" ]] && ok "--check simulates all ${#ENTRIES[@]} patches (would apply: $n_would)" \
  || bad "--check simulated $n_would/${#ENTRIES[@]} patches"
[[ "$(tree_hash "$MOCK")" == "$ORIG" ]] && ok "--check left tree untouched" || bad "--check modified the tree"

check "apply succeeds" "$APPLY" --src "$MOCK"
check "BRANDING: PRODUCT_FULLNAME=Febeco Browser" grep -qx 'PRODUCT_FULLNAME=Febeco Browser' "$MOCK/chrome/app/theme/chromium/BRANDING"
check "BRANDING: PRODUCT_SHORTNAME=Febeco" grep -qx 'PRODUCT_SHORTNAME=Febeco' "$MOCK/chrome/app/theme/chromium/BRANDING"
check "grd: IDS_PRODUCT_NAME Febeco Browser" grep -A1 'IDS_PRODUCT_NAME"' "$MOCK/chrome/app/chromium_strings.grd" -q -e 'Febeco Browser'
check_not "grd: no Chromium product name left" grep -qx '        Chromium' "$MOCK/chrome/app/chromium_strings.grd"
check "linux user-data-dir febeco-browser" grep -q '"febeco-browser"' "$MOCK/chrome/common/chrome_paths_linux.cc"
check "win product path Febeco Browser" grep -q 'kProductPathName\[\] = L"Febeco Browser"' "$MOCK/chrome/install_static/chromium_install_modes.cc"
check "telemetry default hook registered" grep -q 'febeco::RegisterPrivacyDefaults(registry);' "$MOCK/chrome/browser/prefs/browser_prefs.cc"
check "metrics default false" grep -q 'kMetricsReportingEnabled' "$MOCK/chrome/browser/febeco/febeco_privacy_defaults.cc"
check "dual-pilot bridge added" test -f "$MOCK/chrome/browser/febeco/febeco_dual_pilot_bridge.cc"
check "dual-pilot in BUILD.gn" grep -q 'febeco_dual_pilot_bridge.cc' "$MOCK/chrome/browser/febeco/BUILD.gn"
check "dual-pilot loopback-only default" grep -q 'http://127.0.0.1:' "$MOCK/chrome/browser/febeco/febeco_dual_pilot_bridge.h"
APPLIED="$(tree_hash "$MOCK")"

"$APPLY" --src "$MOCK" >"$LOG" 2>&1; rc=$?
n_skip="$(grep -c 'skip (already applied)' "$LOG")"
[[ $rc == 0 && "$n_skip" == "${#ENTRIES[@]}" ]] && ok "re-apply is idempotent (skipped $n_skip)" || bad "re-apply rc=$rc skipped=$n_skip"
[[ "$(tree_hash "$MOCK")" == "$APPLIED" ]] && ok "re-apply left tree unchanged" || bad "re-apply changed the tree"
check "--check on applied tree passes" "$APPLY" --src "$MOCK" --check

# Partial stack: only 0001+0002 applied, then the full series resumes at 0003.
"$APPLY" --src "$MOCK" --reverse >/dev/null 2>&1
printf '%s\n' "${ENTRIES[0]}" "${ENTRIES[1]}" > "$TMP/series-partial"
cp "$PATCHES"/*.patch "$TMP/"
check "partial series (2 patches) applies" "$APPLY" --src "$MOCK" --series "$TMP/series-partial"
"$APPLY" --src "$MOCK" --check >"$LOG" 2>&1
check "--check on partial tree reports 2 applied" grep -q '2 applied' "$LOG"
"$APPLY" --src "$MOCK" >"$LOG" 2>&1; rc=$?
[[ $rc == 0 ]] && grep -q 'changed=2 skipped=2' "$LOG" && ok "full series resumes from 0003 (changed=2 skipped=2)" || bad "resume from partial stack rc=$rc"
[[ "$(tree_hash "$MOCK")" == "$APPLIED" ]] && ok "resumed tree equals fully-applied tree" || bad "resumed tree differs"

check "--reverse succeeds" "$APPLY" --src "$MOCK" --reverse
[[ "$(tree_hash "$MOCK")" == "$ORIG" ]] && ok "reverse restores byte-identical tree" || bad "reverse did not restore the original tree"
check_not "reverse removed new febeco files" test -e "$MOCK/chrome/browser/febeco/BUILD.gn"
check "re-reverse is idempotent" "$APPLY" --src "$MOCK" --reverse

# Conflict: break 0003's context; 0001/0002 must be rolled back automatically.
sed -i 's/ChromeMetricsServiceClient::RegisterPrefs(registry);/UpstreamChangedThisLine(registry);/' \
  "$MOCK/chrome/browser/prefs/browser_prefs.cc"
BROKEN="$(tree_hash "$MOCK")"
check_not "--check detects conflict" "$APPLY" --src "$MOCK" --check
check_not "apply fails on conflict" "$APPLY" --src "$MOCK"
[[ "$(tree_hash "$MOCK")" == "$BROKEN" ]] && ok "conflict rolled back earlier patches (tree unchanged)" || bad "conflict left a half-patched tree"
rm -rf "$MOCK"; cp -a "$FIXTURE" "$MOCK"

check_not "missing --src fails" "$APPLY" --src "$TMP/does-not-exist"
printf '0001-febeco-branding-strings.patch\n9999-febeco-missing.patch\n' > "$TMP/series"
check_not "series with missing entry is rejected" "$APPLY" --src "$MOCK" --series "$TMP/series"
[[ "$(tree_hash "$MOCK")" == "$ORIG" ]] && ok "rejected series did not touch tree" || bad "rejected series touched tree"

echo "[5] build-chromium.sh args.gn sync (mock)"
check "--sync-only copies args.gn" "$SCRIPTS/build-chromium.sh" --src "$MOCK" --sync-only
check "out/FebecoRelease/args.gn identical" cmp -s "$ARGS" "$MOCK/out/FebecoRelease/args.gn"
"$SCRIPTS/build-chromium.sh" --src "$MOCK" --sync-only >"$LOG" 2>&1
check "--sync-only is idempotent" grep -q 'args.gn up to date' "$LOG"
"$SCRIPTS/build-chromium.sh" --src "$MOCK" --no-patches --dry-run -j 24 >"$LOG" 2>&1
check "dry-run plans gn gen out/FebecoRelease" grep -q '+ gn gen out/FebecoRelease' "$LOG"
check "dry-run plans autoninja -j 24" grep -q '+ autoninja -j 24 -C out/FebecoRelease chrome' "$LOG"
check_not "build refuses invalid -j" "$SCRIPTS/build-chromium.sh" --src "$MOCK" -j abc --dry-run

echo "[6] bootstrap-chromium.sh dry run (no network)"
check_not "bootstrap rejects HDD root" "$SCRIPTS/bootstrap-chromium.sh" --root /media/hdd/chromium --dry-run --tag 1.2.3.4
check_not "bootstrap rejects bad tag" "$SCRIPTS/bootstrap-chromium.sh" --root "$TMP/root" --dry-run --tag latest
mkdir -p "$TMP/root/depot_tools/.git"; touch "$TMP/root/depot_tools/python3_bin_reldir.txt"
"$SCRIPTS/bootstrap-chromium.sh" --root "$TMP/root" --dry-run --depot-tools-only >"$LOG" 2>&1
check "bootstrap skips existing depot_tools" grep -q 'already present' "$LOG"

echo
echo "verify-thin-fork: PASS=$PASS FAIL=$FAIL"
(( FAIL == 0 )) && { echo "RESULT: 100% PASS"; exit 0; }
echo "RESULT: FAILED"; exit 1
