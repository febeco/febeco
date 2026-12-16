# Febeco Browser — C-2 Thin-Fork Chromium Build Guide

> **Architecture**: **C-2 Thin-Fork** (Brave-style minimal patch overlay on upstream Chromium + 100% reuse of the Rust core in `crates/*`).  
> **Primary Build Host**: the build host (Ubuntu 24.04, 28 threads, 125 GiB RAM, Samsung SSD 980 PRO 1.8 TB NVMe `ROTA=0` / 1.7 TB free, NVIDIA RTX 3080).

---

## 1. Design Principles (Thin-Fork Policy)

1. **100% Chrome Web Store & MV3 Extension Compatibility**: Built directly on upstream Chromium so everyday users keep full extension, login, DRM/Widevine, and web-standard parity.
2. **Minimal C++ Patch Surface (10–30 files max)**:
   - Keep C++ modifications strictly limited to **Febeco branding** (`Febeco Browser`, `febeco`, `assets/febeco.ico`, Dual-Pilot `#0B0D12` / `#3B82F6` / `#F97316` theme tokens), **telemetry stripping**, and **minimal CDP/extension hooks**.
   - Keep all browser intelligence, MoE routing, speed toggles (`--pure`, `--media-boost`, `--turbo`, `--block-bloat`), MCP tools, and Pro DLL loading inside the Rust workspace (`crates/*`).
3. **Default = 100% Pure Chromium**: Zero destructive defaults; all acceleration, tracker blocking, and AI Dual-Pilot controls are explicit toggles.
4. **Automated Security Rebase Ready**: Storing patches as a thin overlay ([`patches/`](patches/series), applied by [`scripts/apply-patches.sh`](scripts/apply-patches.sh)) allows periodic upstream Chromium stable/CVE tag rebases with minimal merge surface.

---

## 2. Storage Layout (NVMe vs HDD)

Never check out the multi-gigabyte Chromium source tree inside the Febeco repository, and **never place Chromium or Rust build directories on a rotational HDD**.

Upstream Chromium (`~400k+` small source files, `gclient sync`, `gn gen`, `autoninja` C++ compilation, ThinLTO linking) and Rust incremental builds are bottlenecked by **random I/O and filesystem metadata latency**. On a spinning disk, sync/compile/link times get an order of magnitude slower. Keep source trees, Chromium `src/` + `out/` and `CARGO_TARGET_DIR` on an SSD/NVMe (`ROTA=0`), and use HDDs only for sequential or archival data (logs, release archives, Docker `data-root`).

Defaults used by the scripts (override with environment variables):

| Variable | Default | Used for |
| :--- | :--- | :--- |
| `FEBECO_CHROMIUM_ROOT` | `$HOME/nvme-builds/chromium-febeco` | depot_tools + Chromium `src/` (the launcher also looks for `src/out/FebecoRelease/chrome` here) |
| `CARGO_TARGET_DIR` | `$HOME/nvme-builds/cargo-target` | Rust build cache |

### Directory Layout (Outside Git Repo)

```text
<febeco repo>/                                       # Git repo (Rust core, chromium-fork configs)
$HOME/nvme-builds/
├── cargo-target/                                    # Shared NVMe Rust build cache (CARGO_TARGET_DIR)
└── chromium-febeco/
    ├── depot_tools/                                 # Google depot_tools
    └── src/                                         # Upstream Chromium checkout (~120–180 GB with out/)
        └── out/FebecoRelease/
            └── args.gn                              # Copied from <febeco repo>/chromium-fork/args.gn
```

### Rust Core NVMe Target Configuration

When building or testing the companion Rust workspace (`crates/*`) directly, always route Cargo build artifacts to NVMe via `CARGO_TARGET_DIR` (add to `~/.bashrc` or export per session):

```bash
export CARGO_TARGET_DIR=$HOME/nvme-builds/cargo-target
```

---

## 3. One-Time Host Setup (Ubuntu 24.04)

All steps are scripted and idempotent (re-running skips finished work). No script ever runs `sudo`; the one step that needs root is printed as a command for a human to run once.

```bash
cd <febeco repo>/chromium-fork

# 1. Read-only readiness check (NVMe free space + ROTA, RAM, CPU threads, git/python3,
#    depot_tools, clang/lld/ninja, Ubuntu build packages). Prints exact fix commands.
./scripts/check-host-prereqs.sh                 # exit 1 while anything is FAIL
./scripts/check-host-prereqs.sh --bootstrap-only  # skip the apt build-package check

# 2. Clone + bootstrap depot_tools into $HOME/nvme-builds/chromium-febeco/depot_tools
./scripts/bootstrap-chromium.sh --depot-tools-only

# 3. Ubuntu build dependencies (one time, needs sudo, run manually)
#    exact package list comes from step 1; after the fetch the full set is:
#    sudo $HOME/nvme-builds/chromium-febeco/src/build/install-build-deps.sh --no-prompt --no-arm --no-chromeos-fonts

# 4. Fetch Chromium (~50 GB) and pin a stable tag (default: current Linux Stable
#    from chromiumdash; pin explicitly for reproducible builds)
./scripts/bootstrap-chromium.sh --tag <X.Y.Z.W>   # or CHROMIUM_TAG=<X.Y.Z.W>
./scripts/bootstrap-chromium.sh --tag <X.Y.Z.W> --dry-run   # show the plan only
```

`bootstrap-chromium.sh` does: `git clone depot_tools` → `ensure_bootstrap` → `fetch --nohooks --no-history chromium` (refuses with < 200 GB free or an HDD path) → `git checkout -B febeco-<TAG> refs/tags/<TAG>` → `gclient sync -D --no-history --with_tags --revision src@refs/tags/<TAG>` → `gclient runhooks`, then writes `$HOME/nvme-builds/chromium-febeco/.febeco-bootstrap-<TAG>.stamp`. Overrides: `FEBECO_CHROMIUM_ROOT` (or `--root`), `CHROMIUM_TAG` (or `--tag`).

---

## 4. Configuring & Building Febeco Chromium

```bash
cd <febeco repo>/chromium-fork
./scripts/apply-patches.sh --check     # dry run: simulate the whole series, change nothing
./scripts/build-chromium.sh            # sync args.gn -> apply patches -> gn gen -> autoninja -j 24 chrome
```

`build-chromium.sh` steps:

1. Copies [`args.gn`](args.gn) to `src/out/FebecoRelease/args.gn` (skipped when identical; `--sync-only` stops here).
2. Runs `apply-patches.sh` (idempotent; `--no-patches` skips it).
3. `gn gen out/FebecoRelease` and `autoninja -j 24 -C out/FebecoRelease chrome` (24 of 28 threads, leaving headroom for OS/herdr/agents).

Options: `-j N` (or `FEBECO_JOBS`), `--target T` (repeatable), `--out DIR`, `--src DIR`, `--dry-run`. It refuses to build under `/data` or `/media`.

### Key Build Knobs in [`args.gn`](args.gn)

| Category | Flags | Purpose |
| :--- | :--- | :--- |
| **Release & Size** | `is_official_build = true`, `is_chrome_branded = false`, `symbol_level = 0` | Production-grade binary without multi-GB debug symbols |
| **Host Tuning** | `use_thin_lto = true`, `use_lld = true`, `concurrent_links = 4` | Fast ThinLTO linking tuned for 28 threads + 125 GiB RAM |
| **Telemetry-Free** | `use_official_google_api_keys = false`, `enable_reporting = false`, `enable_rlz = false`, `safe_browsing_mode = 0`, `disable_fieldtrial_testing_config = true` | Strips Google API keys, RLZ tracking, reporting beacons, and remote field-trial seeds |
| **Media & DRM** | `proprietary_codecs = true`, `ffmpeg_branding = "Chrome"`, `enable_widevine = true`, `use_vaapi = true` | Full H.264/AAC/AV1 + Widevine + Linux VA-API hardware decode |

---

## 5. Thin-Patch Overlay (`patches/`)

The series is applied in order from [`patches/series`](patches/series) (one file name per line, `#` comments allowed). Budget: **≤ 30 upstream files** in total; the current series touches 11 (6 upstream + 5 new `chrome/browser/febeco/` files).

| Patch | Upstream files | Change |
| :--- | :--- | :--- |
| `0001-febeco-branding-strings.patch` | `chrome/app/theme/chromium/BRANDING`, `chrome/app/chromium_strings.grd` | Product name `Febeco Browser`, short name `Febeco`, installer names, Mac bundle id `io.febeco.Browser` |
| `0002-febeco-profile-constants.patch` | `chrome/common/chrome_paths_linux.cc`, `chrome/install_static/chromium_install_modes.cc` | Isolated user-data-dir: Linux `~/.config/febeco-browser` (override `FEBECO_CONFIG_HOME`), Windows `%LOCALAPPDATA%\Febeco\Febeco Browser`; existing Chrome/Chromium profiles are never touched |
| `0003-febeco-telemetry-strip.patch` | `chrome/browser/prefs/browser_prefs.cc`, `chrome/browser/BUILD.gn`, new `chrome/browser/febeco/{BUILD.gn,febeco_privacy_defaults.*}` | UMA/metrics reporting defaults to off (policy and explicit user opt-in still work); complements the `args.gn` flags (RLZ, reporting, Google API keys, Safe Browsing) |
| `0004-febeco-dual-pilot-hook.patch` | new `chrome/browser/febeco/febeco_dual_pilot_bridge.*` | Loopback-only bridge endpoint (`http://127.0.0.1:47800`, override `FEBECO_DUAL_PILOT_ENDPOINT`) and Dual-Pilot theme tokens. Off unless `--febeco-dual-pilot` is passed, so the default New Tab stays pure Chromium |

App icons (`chrome/app/theme/chromium/`) are swapped by copying `assets/brand/` PNGs, not by a patch.

### `apply-patches.sh`

```bash
./scripts/apply-patches.sh [--src DIR] [--series FILE] [--check] [--reverse]
```

- Uses `git apply` (strict, no fuzz). The series is treated as a stack: the number of patches already applied is detected on a shadow copy of only the touched files, so re-running is a no-op and a partially applied tree resumes where it stopped.
- `--check` simulates the whole series on that shadow copy and leaves `src/` untouched. It exits 1 on any conflict.
- On a conflict during a real run, the patches applied in that run are rolled back, so the tree is never left half-patched.
- `--reverse` un-applies the series from the last patch down (for a clean upstream rebase).

### Rebasing onto a new Chromium stable tag

Patch context comes from upstream excerpts. After bumping the tag, run `--check` first. If a patch conflicts, apply the series by hand, resolve the conflict, and regenerate the patch with `git diff` from `src/`, keeping the `From:`/`Subject:` header.

---

## 6. Verification

```bash
./tests/verify-thin-fork.sh   # no network, no sudo, no Chromium checkout needed
```

Checks:

1. `bash -n` and the executable bit on every script. `--help` works. No script runs a blocking `sudo`.
2. `args.gn` has every required telemetry-free, release and media flag (`enable_rlz = false`, `use_official_google_api_keys = false`, `proprietary_codecs = true`, `enable_widevine = true`, `use_vaapi = true`, …) with no Google API key and no duplicate keys.
3. `patches/series` integrity: every entry exists, there are no orphan or duplicate patches, numbering is in order, headers are well-formed, every patch parses with `git apply --numstat`, and the series stays within the 30-file budget.
4. A mock Chromium tree from [`tests/fixtures/mock-chromium-src/`](tests/fixtures/mock-chromium-src) is copied into `/tmp`, then the test runs `--check` (tree untouched), applies the series, checks the branding, profile, telemetry and Dual-Pilot content, re-applies (idempotent), resumes from a partial stack, runs `--reverse` (byte-identical to the original), and confirms a forced conflict is rolled back.
5. `build-chromium.sh --sync-only` (args.gn copy plus idempotency) and the `--dry-run` command plan (`gn gen out/FebecoRelease`, `autoninja -j 24`).
6. `bootstrap-chromium.sh` guards: rejects HDD paths and bad tags, and skips an existing depot_tools.

> For Windows x64 `mini_installer` builds (`FebecoSetup-<ver>-x64.exe`), use the same telemetry-free flags in `args.gn` with `target_os = "win"` (removing `use_vaapi = true`) on a Windows MSVC build host or cross-compile sysroot, then package alongside the Rust core (`febeco.exe`, `febeco-browser.exe`, `extension/`) via `installer/febeco.iss`.
