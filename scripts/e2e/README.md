# Release E2E gate

Real-install checks every release must pass on Ubuntu, an NVIDIA Windows PC
and a Ryzen/Radeon Windows PC before tagging, pushing or publishing.

1. `python3 scripts/e2e/fake-update-server.py <dir> <base-url> [--port 18765]`
   serves a fake `v9.9.9` feed (`latest.json`, dummy assets, `SHA256SUMS.txt`)
   and `page.html`, so the "↻ 업데이트 재시작" pill can be checked without a real release.
2. Windows: copy `FebecoSetup-<ver>-x64.exe`, `install.ps1`, `windows-test.ps1`
   (placeholders `__VERSION__`, `__UPDATE_BASE__` filled in) and a Pro key in
   `key.txt` to `%USERPROFILE%\fbc-e2e`, then run install (`schtasks /it /rl highest`)
   and test (`schtasks /it`) in the logged-on user's session. ssh sessions
   cannot reach the Windows credential store or the desktop.
3. Ubuntu: install the tar.gz with `HOME=<temp>` (symlink the runtime) and
   launch with `--port 9333` so a running Febeco is left alone; point
   `FEBECO_UPDATE_URL` at a feed whose asset URLs this host can reach.

Pass criteria (`e2e.log`):

| R | Check |
|---|---|
| R1 | installed in `C:\Program Files\Febeco`, `runtime\febeco-runtime.exe` present, no `runtime\chrome.exe`; exactly one Apps & features entry and one Start launcher (`apps_features_entries=1 start_launchers=1`) |
| R2 | runtime processes report Description/Product "Febeco Browser"; none named "...for Testing" |
| R3 | main process has `--test-type=gpu` (Chrome for Testing runtime); no infobar; window title has no "Chrome for Testing" |
| R4 | CDP `/json/version` answers |
| R5 | `febeco pro --activate` succeeds and Pro GPU flags are on the command line |
| R6 | page carries `data-febeco-update={"state":"ready","latest":"9.9.9"}` and the pill is visible |

R8 (stale active port): with `active-port.txt` set to a dead port, `febeco mcp --auto-launch`
must attach to the running browser (`active_port` corrected, `init_ok=True`) and must not open
another window (`pages_before == pages_after`). On Ubuntu check the window count the same way.
