# Builds febeco_dxgi_capture.dll and its hardware test with MSVC x64, then runs
# the test with FEBECO_PROF=1. Outputs land next to this script (git-ignored).
#   powershell -ExecutionPolicy Bypass -File build.ps1 [-NoTest] [-NoDesktop]
param(
    [switch]$NoTest,
    [switch]$NoDesktop,
    [string]$VcVars = 'C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\VC\Auxiliary\Build\vcvars64.bat'
)
$ErrorActionPreference = 'Stop'

if (-not (Test-Path $VcVars)) {
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path $vswhere) {
        $root = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        if ($root) { $VcVars = Join-Path $root 'VC\Auxiliary\Build\vcvars64.bat' }
    }
}
if (-not (Test-Path $VcVars)) { throw "vcvars64.bat not found: $VcVars" }

# Zero-readback guard: the library must never create CPU-readable resources.
$forbidden = Select-String -Path "$PSScriptRoot\dxgi_capture.cpp" -Pattern '\bMap\s*\(|USAGE_STAGING|CPU_ACCESS_READ'
if ($forbidden) { throw "CPU readback construct in dxgi_capture.cpp: $($forbidden -join '; ')" }

$cflags = '/nologo /std:c++17 /O2 /W4 /WX /EHsc /MT'
$batch = Join-Path ([IO.Path]::GetTempPath()) "febeco_dxgi_build_$PID.cmd"
@"
@echo off
call "$VcVars" >nul
if errorlevel 1 exit /b 1
cl $cflags /LD dxgi_capture.cpp /Fe:febeco_dxgi_capture.dll /link d3d11.lib dxgi.lib
if errorlevel 1 exit /b 1
cl $cflags test_dxgi_capture.cpp /Fe:test_dxgi_capture.exe /link febeco_dxgi_capture.lib d3d11.lib dxgi.lib
if errorlevel 1 exit /b 1
"@ | Set-Content -Path $batch -Encoding Default

Push-Location $PSScriptRoot
try {
    & cmd.exe /d /c $batch
    if ($LASTEXITCODE -ne 0) { throw "build failed ($LASTEXITCODE)" }
    if ($NoTest) { return }

    $testArgs = @()
    if ($NoDesktop) { $testArgs += '--no-desktop' }
    $log = Join-Path ([IO.Path]::GetTempPath()) "febeco_dxgi_prof_$PID.log"
    $oldProf = $env:FEBECO_PROF
    $env:FEBECO_PROF = '1'
    try {
        # Redirect through cmd: PowerShell 5.1 turns native stderr into errors.
        & cmd.exe /d /c "`"`"$PSScriptRoot\test_dxgi_capture.exe`" $testArgs 2>`"$log`"`""
        $code = $LASTEXITCODE
    } finally {
        $env:FEBECO_PROF = $oldProf
    }
    $prof = @(Get-Content $log)
    Remove-Item $log
    Write-Host "FEBECO_PROF stderr: $($prof.Count) lines, sample:"
    $prof | Group-Object { ($_ -split ' ')[2] -replace '=.*' } | ForEach-Object { Write-Host "  $($_.Group[-1])" }
    if ($code -ne 0) { throw "test failed ($code)" }
    if (-not ($prof -match '^\[febeco-prof\] dxgi .*capture_ms=')) { throw 'FEBECO_PROF=1 produced no stage timings' }
} finally {
    Pop-Location
    Remove-Item $batch -ErrorAction SilentlyContinue
}
