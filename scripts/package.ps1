# Build the release exe and the Inno Setup installer into dist\.
# Usage: powershell -ExecutionPolicy Bypass -File scripts\package.ps1
param([string]$ExpectedTag)

$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)

$metadata = cargo metadata --format-version 1 --no-deps --locked
if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed" }
$version = ($metadata | ConvertFrom-Json).packages[0].version
$installer = 'installer\pullpilot.iss'
$versionLine = '#define AppVersion "{0}"' -f $version
if ((Get-Content -LiteralPath $installer) -cnotcontains $versionLine) {
    throw "Set AppVersion in $installer to match Cargo.toml ($version)."
}
if ($ExpectedTag -and $ExpectedTag -cne "v$version") {
    throw "Tag '$ExpectedTag' does not match Cargo.toml (expected v$version)."
}

cargo build --release --locked
if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }

$exe = Get-Item -LiteralPath 'target\release\pullpilot.exe'
if ($exe.VersionInfo.ProductVersion -cne $version -or $exe.VersionInfo.FileVersion -cne $version) {
    throw "pullpilot.exe has missing or mismatched version resources. Check windres and assets/app.rc (expected $version)."
}

# Inno Setup's ISCC.exe: the real scoop install first, then standard locations,
# then PATH. Scoop's shim launcher can fail to spawn ISCC (especially from a
# terminal started by another process), so a shim is resolved to its target.
function Resolve-IsccShim([string]$path) {
    $shimFile = [System.IO.Path]::ChangeExtension($path, '.shim')
    if (Test-Path -LiteralPath $shimFile) {
        foreach ($line in Get-Content -LiteralPath $shimFile) {
            if ($line -match '^\s*path\s*=\s*"([^"]+)"') {
                $target = $Matches[1]
                if (Test-Path -LiteralPath $target) { return $target }
            }
        }
    }
    return $path
}
$candidates = @()
foreach ($homeDir in @($env:USERPROFILE, $env:HOME, $(if ($env:HOMEDRIVE -and $env:HOMEPATH) { "$env:HOMEDRIVE$env:HOMEPATH" }))) {
    if ($homeDir) {
        $candidates += "$homeDir\scoop\apps\inno-setup\current\ISCC.exe"
        $candidates += "$homeDir\scoop\shims\ISCC.exe"
    }
}
$candidates += @(
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "${env:ProgramFiles(x86)}\Inno Setup 7\ISCC.exe",
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
    "$env:LOCALAPPDATA\Programs\Inno Setup 7\ISCC.exe",
    "C:\Program Files\Inno Setup 6\ISCC.exe",
    "C:\Program Files\Inno Setup 7\ISCC.exe"
)
$iscc = $candidates | Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -First 1
if (-not $iscc) {
    $cmd = Get-Command iscc -ErrorAction SilentlyContinue
    if ($cmd) { $iscc = $cmd.Source }
}
if (-not $iscc) {
    throw "Inno Setup (ISCC.exe) not found. Install it once with: scoop install inno-setup   (or: winget install JRSoftware.InnoSetup)"
}
$iscc = Resolve-IsccShim $iscc

& $iscc $installer
if ($LASTEXITCODE -ne 0) { throw "ISCC failed" }
$setup = Get-Item -LiteralPath "dist\PullPilot-Setup-$version.exe"
Write-Host ""
Write-Host "Installer written to: $($setup.FullName)"
