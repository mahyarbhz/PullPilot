# Build the release exe and the Inno Setup installer into dist\.
# Usage (from anywhere):  powershell -ExecutionPolicy Bypass -File scripts\package.ps1
$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release
if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }

# Inno Setup's ISCC.exe: scoop shim first, then the usual installer locations, then PATH.
$candidates = @(
    "$env:USERPROFILE\scoop\shims\ISCC.exe",
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "${env:ProgramFiles(x86)}\Inno Setup 7\ISCC.exe",
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
    "$env:LOCALAPPDATA\Programs\Inno Setup 7\ISCC.exe",
    "C:\Program Files\Inno Setup 6\ISCC.exe",
    "C:\Program Files\Inno Setup 7\ISCC.exe"
)
$iscc = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) {
    $cmd = Get-Command iscc -ErrorAction SilentlyContinue
    if ($cmd) { $iscc = $cmd.Source }
}
if (-not $iscc) {
    throw "Inno Setup (ISCC.exe) not found. Install it once with: scoop install inno-setup   (or: winget install JRSoftware.InnoSetup)"
}

& $iscc "installer\pullpilot.iss"
if ($LASTEXITCODE -ne 0) { throw "ISCC failed" }
Write-Host ""
Write-Host "Installer written to: $(Join-Path (Get-Location) 'dist')"
