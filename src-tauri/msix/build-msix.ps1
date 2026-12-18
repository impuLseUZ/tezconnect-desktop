<#
.SYNOPSIS
  Builds the Microsoft Store package (MSIX) of Tez Connect from the release build.

.DESCRIPTION
  Layout in src-tauri\target\msix\layout: tezconnect.exe, tile icons, AppxManifest.xml filled
  in from identity.json (Partner Center) and the version in Cargo.toml. Then one of:
    (default)    pack it into src-tauri\target\msix\TezConnect_<version>_x64.msix for the Store
                 (unsigned: the Store signs it);
    -Register    install the layout on this PC for testing (needs Windows Developer Mode;
                 the app then runs from the layout folder, so keep it);
    -Unregister  remove that test installation.
  Everything is written inside this project; the script refuses to run elsewhere.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File src-tauri\msix\build-msix.ps1 -Build
#>
param(
  # Run `npx tauri build --no-bundle` first.
  [switch]$Build,
  [switch]$Register,
  [switch]$Unregister
)

$ErrorActionPreference = 'Stop'

$msixDir = $PSScriptRoot
$tauriDir = Split-Path $msixDir -Parent
$projectDir = Split-Path $tauriDir -Parent
$outDir = Join-Path $tauriDir 'target\msix'
if (-not (Test-Path (Join-Path $projectDir 'package.json')) -or -not (Test-Path (Join-Path $tauriDir 'tauri.conf.json'))) {
  throw "Refusing to run: $msixDir is not src-tauri\msix of the Tez Connect project."
}

$identity = Get-Content (Join-Path $msixDir 'identity.json') -Raw | ConvertFrom-Json
foreach ($field in 'identityName', 'publisher', 'publisherDisplayName') {
  if (-not $identity.$field) { throw "identity.json has no '$field'." }
}

if ($Unregister) {
  Get-AppxPackage -Name $identity.identityName | Remove-AppxPackage
  Write-Host "Removed the test installation of $($identity.identityName)."
  return
}

# Store versions have four parts and the last one must be 0: 0.2.0 -> 0.2.0.0.
$cargo = Get-Content (Join-Path $tauriDir 'Cargo.toml') -Raw
if ($cargo -notmatch '(?m)^version\s*=\s*"(\d+)\.(\d+)\.(\d+)"') { throw 'No x.y.z version in Cargo.toml.' }
$version = "$($Matches[1]).$($Matches[2]).$($Matches[3]).0"

if ($Build) {
  Push-Location $projectDir
  try {
    npx tauri build --no-bundle
    if ($LASTEXITCODE -ne 0) { throw 'tauri build failed.' }
  } finally {
    Pop-Location
  }
}
$exe = Join-Path $tauriDir 'target\release\tezconnect.exe'
if (-not (Test-Path $exe)) { throw "No release build at $exe; run with -Build." }

$layout = Join-Path $outDir 'layout'
if (Test-Path $layout) { Remove-Item $layout -Recurse -Force }
New-Item -ItemType Directory -Force (Join-Path $layout 'Assets') | Out-Null
Copy-Item $exe $layout
foreach ($asset in 'Square44x44Logo', 'Square150x150Logo', 'Square71x71Logo', 'StoreLogo') {
  Copy-Item (Join-Path $tauriDir "icons\$asset.png") (Join-Path $layout 'Assets')
}

function Escape-Xml([string]$text) { [System.Security.SecurityElement]::Escape($text) }
$manifest = (Get-Content (Join-Path $msixDir 'AppxManifest.xml') -Raw -Encoding UTF8).
  Replace('{{IDENTITY_NAME}}', (Escape-Xml $identity.identityName)).
  Replace('{{PUBLISHER}}', (Escape-Xml $identity.publisher)).
  Replace('{{PUBLISHER_DISPLAY_NAME}}', (Escape-Xml $identity.publisherDisplayName)).
  Replace('{{VERSION}}', $version)
[System.IO.File]::WriteAllText((Join-Path $layout 'AppxManifest.xml'), $manifest, (New-Object System.Text.UTF8Encoding $false))

if ($Register) {
  Add-AppxPackage -Register (Join-Path $layout 'AppxManifest.xml') -ForceUpdateFromAnyVersion
  Write-Host "Installed $($identity.identityName) $version for testing from $layout. Start it from the Start menu."
  return
}

$makeappx = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\makeappx.exe' -ErrorAction SilentlyContinue |
  Sort-Object FullName -Descending | Select-Object -First 1
if (-not $makeappx) { throw 'makeappx.exe not found: install the Windows SDK.' }
$package = Join-Path $outDir "TezConnect_$($version)_x64.msix"
& $makeappx.FullName pack /d $layout /p $package /o
if ($LASTEXITCODE -ne 0) { throw 'makeappx failed.' }
Write-Host "Package: $package"
