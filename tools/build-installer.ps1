# Builds the Deck Studio installer: dist/DeckStudio-Setup.exe (own setup window around Tauri's NSIS installer)
# and, if signed, dist/DeckStudio-Setup.exe.sig (deckd's self-update needs it).
#   tools/build-installer.ps1
# Needs: Rust (rust-toolchain.toml), cargo-tauri (cargo install tauri-cli --version "^2" --locked),
# trunk (cargo install trunk --locked).
# Signing for self-update: set TAURI_SIGNING_PRIVATE_KEY (+ TAURI_SIGNING_PRIVATE_KEY_PASSWORD);
# the matching public key is crates/deckd/update-key.pub (built into deckd).
# "Continue": cargo writes progress to stderr, which Windows PowerShell would otherwise turn into errors.
# Failures are caught via $LASTEXITCODE.
$ErrorActionPreference = "Continue"
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
Write-Host "Deck Studio $version"

# 0. New UI (Leptos/WASM, trunk) -> crates/studio-ui/dist, embedded into deckd under /app/
Push-Location crates\studio-ui
try {
    trunk build --release
    if ($LASTEXITCODE) { throw "trunk build" }
}
finally { Pop-Location }

# 1. Backend, as Tauri sidecar (binaries/deckd-<target triple>.exe -> installed as deckd.exe)
cargo build --release --locked -p deckd
if ($LASTEXITCODE) { throw "cargo build deckd" }
$bin = "crates\studio\binaries"
New-Item -ItemType Directory -Force $bin | Out-Null
Copy-Item target\release\deckd.exe "$bin\deckd-x86_64-pc-windows-msvc.exe" -Force

# 2. Node.js for the plugins
& "$PSScriptRoot\fetch-node.ps1"

# 3. App + NSIS installer
Push-Location crates\studio
try {
    cargo tauri build --config tauri.bundle.json -- --locked
    if ($LASTEXITCODE) { throw "cargo tauri build" }
}
finally { Pop-Location }

# 4. Own setup window around the NSIS installer (crates/setup): dist/DeckStudio-Setup.exe, the only installer of a
#    release. It runs the NSIS installer inside silently: for new installs (window), deckd's self-update and the
#    rollback (/P) and the CI install test (/S). The NSIS installer itself stays in target\release\bundle\nsis.
#    The progress bar needs what the installer puts into the install folder: app, deckd and node (uninstall.exe
#    is left out, it is small; the bar stops at 99 % until the installer is done anyway).
$nsis = Get-ChildItem target\release\bundle\nsis -Filter "*_${version}_x64-setup.exe" | Select-Object -First 1
if (-not $nsis) { throw "Kein Installer in target\release\bundle\nsis" }
$installed = (Get-Item target\release\DeckStudio.exe).Length + (Get-Item "$bin\deckd-x86_64-pc-windows-msvc.exe").Length +
    (Get-ChildItem crates\studio\resources\node -Recurse -File | Measure-Object Length -Sum).Sum
$env:DECK_SETUP_PAYLOAD = $nsis.FullName
$env:DECK_SETUP_PAYLOAD_BYTES = "$installed"
try {
    cargo build --release --locked -p setup
    if ($LASTEXITCODE) { throw "cargo build setup" }
}
finally { Remove-Item Env:DECK_SETUP_PAYLOAD, Env:DECK_SETUP_PAYLOAD_BYTES -ErrorAction SilentlyContinue }
New-Item -ItemType Directory -Force dist | Out-Null
$out = "dist\DeckStudio-Setup.exe"
Copy-Item target\release\DeckStudio-Setup.exe $out -Force
Remove-Item "$out.sig" -ErrorAction SilentlyContinue
# without the payload the setup would only play an install (demo mode)
if ((Get-Item $out).Length -le $nsis.Length) { throw "DeckStudio-Setup.exe enthaelt den Installer nicht" }

# 5. Sign for the self-update (minisign via the Tauri signer: reads TAURI_SIGNING_PRIVATE_KEY / _PASSWORD;
#    deckd checks the .sig against crates/deckd/update-key.pub)
if ($env:TAURI_SIGNING_PRIVATE_KEY) {
    cargo tauri signer sign $out
    if ($LASTEXITCODE -or -not (Test-Path "$out.sig")) { throw "Signieren fehlgeschlagen" }
}
else { Write-Warning "TAURI_SIGNING_PRIVATE_KEY fehlt: Setup ohne .sig - das Self-Update nimmt es nicht an" }
Get-ChildItem dist | Format-Table Name, Length
