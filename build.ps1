# Builds Blink File Explorer (release) and copies it to dist\Blink.exe.
# Usage:  .\build.ps1            (release build)
#         .\build.ps1 -Check     (fast type-check only)
param([switch]$Check)
$ErrorActionPreference = "Continue"
$tc = Join-Path $env:USERPROFILE ".rustup\toolchains"
$sc = Get-ChildItem $tc -Directory | ForEach-Object { Join-Path $_.FullName "lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained" } | Where-Object { Test-Path $_ } | Select-Object -First 1
if ($sc) { $env:PATH = "$sc;$env:PATH" }
# MinGW-w64 (assembler + linker used by the GNU Rust toolchain)
$mingw = Join-Path $env:USERPROFILE ".flint-mingw\mingw64\bin"
if (Test-Path $mingw) { $env:PATH = "$mingw;$env:PATH" }
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
# Long project paths break build scripts (MAX_PATH): build in a short temp dir.
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $env:TEMP "flint-target" }
Set-Location $PSScriptRoot
if ($Check) { cargo check --release; exit $LASTEXITCODE }
cargo build --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$exe = Join-Path $env:CARGO_TARGET_DIR "release\blink.exe"
New-Item -ItemType Directory -Force (Join-Path $PSScriptRoot "dist") | Out-Null
try {
    Copy-Item $exe (Join-Path $PSScriptRoot "dist\Blink.exe") -Force -ErrorAction Stop
} catch {
    Write-Host "Could not update dist\Blink.exe (is Blink still running?): $_" -ForegroundColor Red
    exit 1
}
Write-Host "Built dist\Blink.exe"
