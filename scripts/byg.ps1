# Bygger AppTester og samler det færdige program i dist\AppTester.
# AirPlay-mappen (UxPlay + GStreamer) bygges i iMirror-projektet og kopieres herfra:
param([string]$AirPlay = "$HOME\src\iphone-mirror-windows\dist\iMirror\AirPlay")
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$out = Join-Path $root 'dist\AppTester'
cargo build --release --manifest-path "$root\Cargo.toml"
if ($LASTEXITCODE) { throw 'Bygningen fejlede' }
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item "$root\target\release\AppTester.exe" $out -Force
if (-not (Test-Path "$out\AirPlay\UxPlay.exe")) {
    if (-not (Test-Path "$AirPlay\UxPlay.exe")) { throw "AirPlay-mappen findes ikke: $AirPlay (se README)" }
    Copy-Item $AirPlay "$out\AirPlay" -Recurse -Force
}
Copy-Item "$root\LICENSE", "$root\licenses" $out -Recurse -Force
"Færdig: $out\AppTester.exe"
