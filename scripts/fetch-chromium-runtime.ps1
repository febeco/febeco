param(
    [string]$OutDir = "",
    [switch]$Force
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
if (-not $OutDir) { $OutDir = Join-Path $RepoRoot "runtime" }

$chromeExe = Join-Path $OutDir "chrome.exe"
if ((Test-Path $chromeExe) -and -not $Force) {
    Write-Host "==> Standalone Chromium runtime already present at $chromeExe"
    exit 0
}

Write-Host "==> Querying official Chrome for Testing stable win64 release..."
$metaUrl = "https://googlechromelabs.github.io/chrome-for-testing/last-known-good-versions-with-downloads.json"
$meta = Invoke-RestMethod -Uri $metaUrl -TimeoutSec 30
$stable = $meta.channels.Stable
$ver = $stable.version
$win64 = $stable.downloads.chrome | Where-Object { $_.platform -eq "win64" } | Select-Object -First 1
if (-not $win64) { throw "win64 download not found in Chrome for Testing metadata" }

$url = $win64.url
Write-Host "==> Downloading Chromium/CfT Stable $ver ($url)..."
$tmpZip = Join-Path $env:TEMP "febeco-chromium-$ver-win64.zip"
$tmpExtract = Join-Path $env:TEMP "febeco-chromium-$ver-extract"
if (Test-Path $tmpExtract) { Remove-Item -Recurse -Force $tmpExtract }

curl.exe -L --fail --retry 3 -o $tmpZip $url
if ($LASTEXITCODE -ne 0) { throw "Download failed with exit code $LASTEXITCODE" }

Write-Host "==> Extracting to $OutDir..."
Expand-Archive -Path $tmpZip -DestinationPath $tmpExtract -Force
$inner = Join-Path $tmpExtract "chrome-win64"
if (-not (Test-Path (Join-Path $inner "chrome.exe"))) {
    throw "Expected chrome-win64\chrome.exe inside archive"
}

if (Test-Path $OutDir) { Remove-Item -Recurse -Force $OutDir }
Move-Item -Path $inner -Destination $OutDir
Set-Content -Path (Join-Path $OutDir "RUNTIME_VERSION.txt") -Value $ver -Encoding ASCII

Remove-Item -Force $tmpZip -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force $tmpExtract -ErrorAction SilentlyContinue

$sizeMb = [math]::Round(((Get-ChildItem $OutDir -Recurse -File | Measure-Object Length -Sum).Sum / 1MB), 1)
Write-Host "==> Standalone Chromium runtime $ver ready at $OutDir ($sizeMb MB uncompressed)"
