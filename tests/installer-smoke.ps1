# Installs Deck Studio silently, checks that it runs, uninstalls it and checks that it is gone.
#   tests/installer-smoke.ps1 dist\DeckStudio-Setup.exe
# The setup runs with /S: no window, it runs the NSIS installer inside silently and returns its exit code.
# Used by .github/workflows/release-app.yml and in Windows Sandbox (tests/sandbox/install.wsb).
# Leaves %LOCALAPPDATA%\DeckStudio (user data) in place, like an uninstall without "delete app data".
param([Parameter(Mandatory)] [string]$Setup)
$ErrorActionPreference = "Stop"

$inst = Join-Path $env:LOCALAPPDATA "Deck Studio"
$data = Join-Path $env:LOCALAPPDATA "DeckStudio"
$runKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$Setup = (Resolve-Path $Setup).Path
$version = (Get-Item $Setup).VersionInfo.ProductVersion
if (-not $version) { throw "FEHLER: $Setup hat keine Versionsinfo" }

function Check([bool]$ok, [string]$what) {
    if (-not $ok) { throw "FEHLER: $what" }
    Write-Host "ok  $what"
}

# Start-Process -Wait would also wait for deckd (started by the installer): wait for the process itself only
function Run-Wait([string]$exe, [string]$arguments) {
    $p = [Diagnostics.Process]::Start($exe, $arguments)
    $p.WaitForExit()
    return $p.ExitCode
}

function Wait-Until([scriptblock]$cond, [int]$seconds) {
    $end = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $end) {
        if (& $cond) { return $true }
        Start-Sleep -Milliseconds 500
    }
    return [bool](& $cond)
}

# --- install
$code = Run-Wait $Setup "/S"
Check ($code -eq 0) "Setup endet mit 0 (war $code)"
foreach ($f in "DeckStudio.exe", "deckd.exe", "node\node.exe", "uninstall.exe") {
    Check (Test-Path (Join-Path $inst $f)) "$f installiert"
}
$node = & (Join-Path $inst "node\node.exe") --version
Check ($node -like "v*") "node.exe laeuft ($node)"
Check ((Get-ItemProperty $runKey).DeckStudio -eq "`"$inst\deckd.exe`"") "Autostart eingetragen"

# --- the backend was started by the installer
$rt = Join-Path $data "run\deckd.json"
Check (Wait-Until { Test-Path $rt } 30) "deckd laeuft (run\deckd.json)"
$r = Get-Content $rt -Raw | ConvertFrom-Json
$about = $null
Wait-Until { try { $script:about = Invoke-RestMethod "http://127.0.0.1:$($r.port)/api/about" -Headers @{ Authorization = "Bearer $($r.token)" }; $true } catch { $false } } 20 | Out-Null
Check ($about.version -eq $version) "API antwortet, Version $($about.version)"
$code = try { Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:$($r.port)/api/state" | Out-Null; 200 } catch { [int]$_.Exception.Response.StatusCode }
Check ($code -eq 401) "API ohne Token: 401"

# --- language: the installer stores it, deckd uses it, the app can switch it
$langKey = "HKCU:\Software\traxonLp\Deck Studio"
$langId = [string](Get-ItemProperty $langKey -ErrorAction SilentlyContinue)."Installer Language"
Check ($langId -in "1031", "1033") "Sprache gespeichert ($langId)"
$codes = @{ "1031" = "de"; "1033" = "en" }
Check ($about.language -eq $codes[$langId]) "deckd nutzt die Sprache ($($about.language))"
$auth = @{ Authorization = "Bearer $($r.token)" }
$other = if ($langId -eq "1031") { "en" } else { "de" }
Invoke-RestMethod -Method Post "http://127.0.0.1:$($r.port)/api/language" -Headers $auth -ContentType "application/json" -Body "{`"lang`":`"$other`"}" | Out-Null
$now = [string](Get-ItemProperty $langKey)."Installer Language"
Check ($codes[$now] -eq $other) "Sprache in der App umgestellt ($now)"
$page = (Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:$($r.port)/").Content
Check ($page -like "*<html lang=`"$other`">*") "Oberflaeche in der neuen Sprache"
Invoke-RestMethod -Method Post "http://127.0.0.1:$($r.port)/api/language" -Headers $auth -ContentType "application/json" -Body "{`"lang`":`"$($codes[$langId])`"}" | Out-Null

# --- autostart: switched off in the app, it stays off after an update (installer/hooks.nsh reads the choice)
Check ($about.autostart -eq $true) "deckd meldet Autostart an"
Invoke-RestMethod -Method Post "http://127.0.0.1:$($r.port)/api/autostart" -Headers $auth -ContentType "application/json" -Body '{"on":false}' | Out-Null
Check ($null -eq (Get-ItemProperty $runKey).DeckStudio) "Autostart in der App ausgeschaltet"
Check ((Get-ItemProperty $langKey).Autostart -eq 0) "Wahl gemerkt (Autostart = 0)"
$code = Run-Wait $Setup "/S"
Check ($code -eq 0) "Update (Setup erneut) endet mit 0 (war $code)"
Check ($null -eq (Get-ItemProperty $runKey).DeckStudio) "Autostart bleibt nach dem Update aus"
# deckd was restarted by the update: new port file, new token
$about = $null
Wait-Until { try { $script:r = Get-Content $rt -Raw | ConvertFrom-Json; $script:about = Invoke-RestMethod "http://127.0.0.1:$($script:r.port)/api/about" -Headers @{ Authorization = "Bearer $($script:r.token)" }; $true } catch { $false } } 30 | Out-Null
Check ($about.autostart -eq $false) "deckd meldet Autostart aus"
$auth = @{ Authorization = "Bearer $($r.token)" }
Invoke-RestMethod -Method Post "http://127.0.0.1:$($r.port)/api/autostart" -Headers $auth -ContentType "application/json" -Body '{"on":true}' | Out-Null
Check ((Get-ItemProperty $runKey).DeckStudio -eq "`"$inst\deckd.exe`"") "Autostart in der App wieder eingeschaltet"

# --- uninstall (the NSIS uninstaller copies itself to %TEMP% and returns at once, so wait for the result)
Run-Wait (Join-Path $inst "uninstall.exe") "/S" | Out-Null
Check (Wait-Until { -not (Test-Path (Join-Path $inst "deckd.exe")) } 60) "Programmdateien entfernt"
Check (Wait-Until { -not (Get-Process deckd -ErrorAction SilentlyContinue) } 15) "deckd beendet"
Check ($null -eq (Get-ItemProperty $runKey).DeckStudio) "Autostart entfernt"
Check ($null -eq (Get-ItemProperty $langKey -ErrorAction SilentlyContinue).Autostart) "Autostart-Wahl entfernt"
Check (Test-Path (Join-Path $data "config.json")) "Benutzerdaten bleiben erhalten"
Write-Host "Installer-Test bestanden ($version)"
