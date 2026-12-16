$ErrorActionPreference='Continue'
$out="$env:USERPROFILE\fbc-e2e"; $log="$out\e2e.log"; "" | Set-Content $log
function L($m){ "$m" | Add-Content $log }
$pf="$env:ProgramFiles\Febeco"
L "R1 installed=$(Test-Path "$pf\febeco-browser.exe") runtime_exe=$(Test-Path "$pf\runtime\febeco-runtime.exe") old_chrome_exe=$(Test-Path "$pf\runtime\chrome.exe") cft_marker=$(Test-Path "$pf\runtime\CHROME_FOR_TESTING")"
$k=(Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{8F5E3A2D-9C41-4F7B-A319-FEBEC0000222}_is1' -EA SilentlyContinue)
L "R1 uninstall_entry version=$($k.DisplayVersion) location=$($k.InstallLocation)"
$uninst = @('HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall','HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall','HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall') | ForEach-Object { Get-ChildItem $_ -EA SilentlyContinue } | Where-Object { (Get-ItemProperty $_.PSPath).DisplayName -match 'Febeco' }
$startApps = @(Get-StartApps | Where-Object { $_.Name -match 'Febeco' })
L "R1 apps_features_entries=$(@($uninst).Count) start_apps=$($startApps.Count) start_launchers=$(@($startApps | Where-Object { $_.AppID -notmatch 'unins' }).Count)"
L "R1 cli=$(& "$pf\febeco.exe" --version)"
$key=(Get-Content "$out\key.txt" -Raw).Trim()
$act = & "$pf\febeco.exe" pro --activate $key 2>&1 | Out-String
Remove-Item "$out\key.txt" -Force
L ("R5 activate: " + (($act -split "`n" | Where-Object { $_ -match 'pro_active|pro_plan|message|error' }) -join ' ').Trim())
$env:FEBECO_UPDATE_URL='__UPDATE_BASE__/latest.json'
Start-Process "$pf\febeco-browser.exe" -ArgumentList '__UPDATE_BASE__/page.html'
$t0=Get-Date
for($i=0;$i -lt 50;$i++){ Start-Sleep 2; $m=Get-CimInstance Win32_Process -Filter "Name='febeco-runtime.exe'" | Where-Object { $_.CommandLine -notmatch '--type=' }; if($m){ try { foreach($port in 9222..9232){ Invoke-RestMethod "http://127.0.0.1:$port/json/version" -TimeoutSec 2 | Out-Null; $i=99; break } } catch {} } }
L "R2 startup_seconds=$([int]((Get-Date)-$t0).TotalSeconds)"
Start-Sleep 20
$procs = @(Get-Process febeco-runtime -EA SilentlyContinue)
L "R2 runtime_procs=$($procs.Count) desc=$($procs[0].Description) product=$($procs[0].Product) company=$($procs[0].Company)"
L "R2 cft_named_procs=$(@(Get-Process | Where-Object { $_.Description -match 'for Testing' }).Count)"
$main = Get-CimInstance Win32_Process -Filter "Name='febeco-runtime.exe'" | Where-Object { $_.CommandLine -notmatch '--type=' } | Select-Object -First 1
L "R3 test_type_gpu=$($main.CommandLine -match '--test-type=gpu')"
L "R5 cmdline: $($main.CommandLine)"
$cdp=$null; foreach($port in 9222..9232){ try { $cdp=Invoke-RestMethod "http://127.0.0.1:$port/json/version" -TimeoutSec 3; L "R4 cdp port=$port browser=$($cdp.Browser)"; break } catch {} }
if(-not $cdp){ L "R4 cdp=none" }
function CdpEval($wsUrl, $expr) {
  $ws = New-Object System.Net.WebSockets.ClientWebSocket
  $ws.ConnectAsync([Uri]$wsUrl, [Threading.CancellationToken]::None).Wait()
  $msg = '{"id":1,"method":"Runtime.evaluate","params":{"expression":' + ($expr | ConvertTo-Json) + ',"returnByValue":true}}'
  $b=[Text.Encoding]::UTF8.GetBytes($msg)
  $ws.SendAsync([ArraySegment[byte]]$b,[Net.WebSockets.WebSocketMessageType]::Text,$true,[Threading.CancellationToken]::None).Wait()
  $buf=New-Object byte[] 262144; $r=$ws.ReceiveAsync([ArraySegment[byte]]$buf,[Threading.CancellationToken]::None).Result
  $ws.Dispose()
  return (([Text.Encoding]::UTF8.GetString($buf,0,$r.Count) | ConvertFrom-Json).result.result.value)
}
if ($cdp) {
  $tabs = Invoke-RestMethod "http://127.0.0.1:$port/json/list"
  $page = $tabs | Where-Object { $_.type -eq 'page' -and $_.url -like '*page.html' } | Select-Object -First 1
  if ($page) { L "R6 page_update_attr=$(CdpEval $page.webSocketDebuggerUrl "document.documentElement.getAttribute('data-febeco-update')")" }
  $surl = 'file:///' + (("$pf\extension\settings.html") -replace '\\','/' -replace ' ','%20')
  $st = Invoke-RestMethod -Method Put "http://127.0.0.1:$port/json/new?$surl"
  # Slow first starts (antivirus) can take a while to inject settings: poll.
  foreach ($i in 1..12) {
    Start-Sleep 5
    $txt = CdpEval $st.webSocketDebuggerUrl "JSON.stringify({ver:(document.getElementById('febeco-ver')||{}).textContent, pro:(document.getElementById('pro-pill')||{}).textContent, gpu:(document.getElementById('pro-gpu-status')||{}).textContent, name:(document.getElementById('pro-gpu-name')||{}).textContent, plugin:(document.getElementById('pro-plugin-status')||{}).textContent})"
    if ($txt -notmatch '"gpu":"-"') { break }
  }
  L "R7 settings_page=$txt"
}
if ($cdp) {
  # R8: a stale active-port record must not make an MCP start open another window.
  $ap = "$env:LOCALAPPDATA\febeco\active-port.txt"
  $before = @((Invoke-RestMethod "http://127.0.0.1:$port/json/list") | Where-Object type -eq 'page').Count
  Set-Content $ap '44869'
  $init = '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"e2e","version":"1"}}}'
  $mcpOut = $init | & "$pf\febeco.exe" mcp --auto-launch 2>&1 | Out-String
  Start-Sleep 3
  $after = @((Invoke-RestMethod "http://127.0.0.1:$port/json/list") | Where-Object type -eq 'page').Count
  L "R8 stale_port_mcp pages_before=$before pages_after=$after active_port=$((Get-Content $ap).Trim()) init_ok=$($mcpOut -match 'serverInfo')"
}
L "R5 settings: $((& "$pf\febeco.exe" settings | Out-String) -replace '\s+',' ')"
L "R6 staged_updates: $((Get-ChildItem "$env:LOCALAPPDATA\Febeco\updates" -EA SilentlyContinue | ForEach-Object Name) -join ',')"
L "titles: $((Get-Process febeco-runtime -EA SilentlyContinue | Where-Object MainWindowTitle | ForEach-Object MainWindowTitle) -join ' | ')"
Add-Type -AssemblyName System.Windows.Forms,System.Drawing
$b=[System.Windows.Forms.Screen]::PrimaryScreen.Bounds; $bmp=New-Object Drawing.Bitmap $b.Width,$b.Height; $g=[Drawing.Graphics]::FromImage($bmp); $g.CopyFromScreen($b.Location,[Drawing.Point]::Empty,$b.Size); $bmp.Save("$out\screen.png")
L "done"
