# Publishes a new version of Blink File Explorer to GitHub Releases.
# Everyone running Blink gets an "Update to x.y.z" button the next time they start it.
#
# Usage:  .\release.ps1 1.0.1 "Fixed the convert wheel. Faster thumbnails."
#
# Needs: git, and the GitHub CLI (gh) signed in to the account that owns the repository.
param(
    [Parameter(Mandatory = $true)][string]$Version,
    [string]$Notes = ""
)
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot
$Version = $Version.TrimStart("v", "V")
if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "Version must look like 1.2.3" }
if (git tag --list "v$Version") { throw "v$Version was already released. Pick a higher number." }

# 1. Bump the version in Cargo.toml (the app compares this with GitHub).
$toml = Get-Content Cargo.toml -Raw
$toml = [regex]::Replace($toml, '(?m)^version = "[^"]+"', "version = `"$Version`"", 1)
[IO.File]::WriteAllText((Join-Path $PSScriptRoot "Cargo.toml"), $toml)

# 2. Build dist\Blink.exe
& powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "build.ps1")
if ($LASTEXITCODE -ne 0) { throw "Build failed (is Blink running from dist? Close it and retry)." }

# 3. Commit, tag and push the source.
git add -A
git commit -m "Release v$Version"
git tag "v$Version"
git push
git push origin "v$Version"

# 4. Publish the release with the exe attached (the updater downloads the asset named Blink.exe).
if (-not $Notes) { $Notes = "Blink File Explorer $Version" }
gh release create "v$Version" "dist\Blink.exe" --title "Blink File Explorer $Version" --notes $Notes
Write-Host "Released v$Version. Friends will see the update next time they open Blink." -ForegroundColor Green
