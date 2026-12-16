param(
    [string]$Version = "0.8.9",
    [switch]$SkipCargoBuild
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"

Push-Location $RepoRoot
try {
    if (-not $SkipCargoBuild) {
        Write-Host "==> Building febeco.exe (release)..."
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
    }

    # Brand the bundled Chromium runtime: Task Manager shows the exe's FileDescription,
    # so ship febeco-runtime.exe with Febeco version strings and icon instead of the
    # Chrome for Testing chrome.exe. A marker tells the launcher to suppress the
    # Chrome for Testing infobar (--test-type=gpu).
    $runtimeDir = Join-Path $RepoRoot "runtime"
    $srcExe = Join-Path $runtimeDir "chrome.exe"
    $brandedExe = Join-Path $runtimeDir "febeco-runtime.exe"
    if (Test-Path $srcExe) {
        $info = (Get-Item $srcExe).VersionInfo
        if ("$($info.ProductName) $($info.FileDescription)" -match "for Testing") {
            Set-Content -Path (Join-Path $runtimeDir "CHROME_FOR_TESTING") -Value $info.ProductVersion -Encoding ASCII
        }
        $rcedit = Join-Path $RepoRoot "tools\rcedit-x64.exe"
        if (-not (Test-Path $rcedit)) {
            New-Item -ItemType Directory -Force -Path (Split-Path $rcedit) | Out-Null
            curl.exe -sSL --fail -o $rcedit "https://github.com/electron/rcedit/releases/download/v2.0.0/rcedit-x64.exe"
            if ($LASTEXITCODE -ne 0) { throw "rcedit download failed" }
        }
        Copy-Item -Force $srcExe $brandedExe
        & $rcedit $brandedExe `
            --set-version-string "FileDescription" "Febeco Browser" `
            --set-version-string "ProductName" "Febeco Browser" `
            --set-version-string "CompanyName" "Febeco" `
            --set-version-string "InternalName" "febeco-runtime" `
            --set-version-string "OriginalFilename" "febeco-runtime.exe" `
            --set-icon (Join-Path $RepoRoot "assets\febeco.ico")
        if ($LASTEXITCODE -ne 0) { throw "rcedit failed with exit code $LASTEXITCODE" }
        Remove-Item -Force $srcExe
    }
    if (-not (Test-Path $brandedExe)) { throw "runtime\febeco-runtime.exe missing" }
    # Window titles and menus read the product name from the locale string packs.
    python (Join-Path $RepoRoot "scripts\brand-runtime-paks.py") $runtimeDir
    if ($LASTEXITCODE -ne 0) { throw "brand-runtime-paks.py failed with exit code $LASTEXITCODE" }
    Write-Host "==> Runtime: $((Get-Item $brandedExe).VersionInfo.FileDescription) ($brandedExe)"

    $isccCandidates = @(
        "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
        "C:\Program Files\Inno Setup 6\ISCC.exe"
    )
    if ($env:LOCALAPPDATA) {
        $isccCandidates += Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe"
    }
    $iscc = $isccCandidates | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
    if (-not $iscc) {
        $cmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
        if ($cmd) { $iscc = $cmd.Source }
    }
    if (-not $iscc) {
        throw "Inno Setup 6 (ISCC.exe) not found. Install via: winget install JRSoftware.InnoSetup"
    }

    New-Item -ItemType Directory -Force -Path (Join-Path $RepoRoot "releases") | Out-Null

    Write-Host "==> Building Windows installer via $iscc (version $Version)..."
    & $iscc "/DAppVersion=$Version" (Join-Path $RepoRoot "installer\febeco.iss")
    if ($LASTEXITCODE -ne 0) { throw "ISCC failed with exit code $LASTEXITCODE" }

    $setupExe = Join-Path $RepoRoot "releases\FebecoSetup-$Version-x64.exe"
    if (-not (Test-Path $setupExe)) {
        throw "Expected installer not found at $setupExe"
    }

    $hash = (Get-FileHash -Path $setupExe -Algorithm SHA256).Hash.ToLower()
    $sumFile = Join-Path $RepoRoot "releases\SHA256SUMS.txt"
    "$hash  FebecoSetup-$Version-x64.exe" | Set-Content -Path $sumFile -Encoding ASCII

    $sizeMb = [math]::Round((Get-Item $setupExe).Length / 1MB, 2)
    Write-Host "==> Built: $setupExe ($sizeMb MB)"
    Write-Host "==> SHA256: $hash"
}
finally {
    Pop-Location
}
