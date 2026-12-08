# Downloads node.exe (newest LTS of one major version) for the installer, checked against nodejs.org's SHA256 list.
#   tools/fetch-node.ps1 [-Major 24]
# Result: crates/studio/resources/node/{node.exe,LICENSE} -> installed as <install dir>\node\node.exe,
# where deckd looks first (crates/deckd/src/plugins.rs: node_exe). Ulanzi Studio ships Node 20; 24 is the
# closest LTS that is still supported.
param(
    [int]$Major = 24,
    [string]$Dest = (Join-Path $PSScriptRoot "..\crates\studio\resources\node")
)
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$index = Invoke-RestMethod -UseBasicParsing "https://nodejs.org/dist/index.json"
$rel = $index | Where-Object { $_.version -like "v$Major.*" -and $_.lts } | Select-Object -First 1
if (-not $rel) { throw "Keine LTS-Version von Node $Major gefunden" }
$v = $rel.version
$name = "node-$v-win-x64"

$exe = Join-Path $Dest "node.exe"
if ((Test-Path $exe) -and ((& $exe --version) -eq $v)) {
    Write-Host "node $v ist schon da"
    exit 0
}

$tmp = Join-Path ([IO.Path]::GetTempPath()) ("deck-node-" + [Guid]::NewGuid())
New-Item -ItemType Directory $tmp | Out-Null
try {
    $zip = Join-Path $tmp "$name.zip"
    Invoke-WebRequest -UseBasicParsing "https://nodejs.org/dist/$v/$name.zip" -OutFile $zip
    $sums = (Invoke-WebRequest -UseBasicParsing "https://nodejs.org/dist/$v/SHASUMS256.txt").Content
    if ($sums -is [byte[]]) { $sums = [Text.Encoding]::ASCII.GetString($sums) }
    $line = $sums -split "`n" | Where-Object { $_ -match "^[0-9a-f]{64}\s+$([regex]::Escape($name)).zip\s*$" }
    if (-not $line) { throw "$name.zip steht nicht in SHASUMS256.txt" }
    $want = ($line -split "\s+")[0]
    $have = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
    if ($want -ne $have) { throw "SHA256 von $name.zip stimmt nicht: $have statt $want" }

    Expand-Archive $zip -DestinationPath $tmp
    New-Item -ItemType Directory -Force $Dest | Out-Null
    Copy-Item (Join-Path $tmp "$name\node.exe") $Dest -Force
    Copy-Item (Join-Path $tmp "$name\LICENSE") $Dest -Force
    Write-Host "node $v -> $Dest (sha256 $have)"
}
finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
