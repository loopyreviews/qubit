# Build Qubit for Windows: the install folder, the zip the in-app updater downloads, and (when Inno
# Setup is installed) the per-user installer. Signs with signtool when QUBIT_SIGN_CERT names a
# certificate thumbprint in the user's store.
#
#   powershell -File scripts\bundle-windows.ps1 [output dir]
#
# Writes <out>\Qubit\ (Qubit.exe, bin\qubit.exe, agents\, VERSION),
# <out>\Qubit-<version>-windows-x64.zip and <out>\Qubit-<version>-windows-x64-setup.exe.
param([string]$Out = "target", [switch]$SkipBuild)
$ErrorActionPreference = "Stop"
Set-Location (Split-Path -Parent $PSScriptRoot)

$version = (Get-Content VERSION -Raw).Trim()
if (-not $SkipBuild) {
  cargo build --release -p qubit-app -p qubit-cli
  if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}

$app = Join-Path $Out "Qubit"
if (Test-Path $app) { Remove-Item -Recurse -Force $app }
New-Item -ItemType Directory -Force "$app\bin" | Out-Null
Copy-Item target\release\qubit.exe "$app\Qubit.exe"
# The `qubit` command the app puts on the user's PATH. It only talks to the running app over its
# named pipe; the keys and kubeconfig credentials stay in the app.
Copy-Item target\release\qubit-cli.exe "$app\bin\qubit.exe"
Set-Content -NoNewline -Encoding ascii "$app\VERSION" $version

# What the app adds to coding agents. The Claude plugin links to the shared skill; a Windows
# checkout may hold that link as a text file, so copy the skill in its place.
Copy-Item -Recurse Packaging\agents "$app\agents"
$link = "$app\agents\claude\qubit\skills\qubit"
if (Test-Path $link) { Remove-Item -Recurse -Force $link }
Copy-Item -Recurse Packaging\agents\skills\qubit $link
$plugin = "$app\agents\claude\qubit\.claude-plugin\plugin.json"
(Get-Content $plugin -Raw).Replace('"version": "0.0.0"', "`"version`": `"$version`"") | Set-Content -NoNewline -Encoding utf8 $plugin

function Sign($path) {
  if (-not $env:QUBIT_SIGN_CERT) { return }
  signtool sign /sha1 $env:QUBIT_SIGN_CERT /fd sha256 /tr http://timestamp.digicert.com /td sha256 $path
  if ($LASTEXITCODE -ne 0) { throw "signing $path failed" }
}
Sign "$app\Qubit.exe"
Sign "$app\bin\qubit.exe"
Write-Host "Built $app"

$zip = Join-Path $Out "Qubit-$version-windows-x64.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
# tar.exe (bsdtar) writes the zip the updater unpacks with the same tool.
tar.exe -a -c -f $zip -C $Out Qubit
if ($LASTEXITCODE -ne 0) { throw "packing $zip failed" }
Write-Host "Packed $zip"

$iscc = @("${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
if ($iscc) {
  & $iscc /Q "/DAppVersion=$version" "/DSourceDir=$((Resolve-Path $app).Path)" "/DOutDir=$((Resolve-Path $Out).Path)" "/DIcon=$((Resolve-Path assets\Qubit.ico).Path)" Packaging\windows\qubit.iss
  if ($LASTEXITCODE -ne 0) { throw "building the installer failed" }
  $setup = Join-Path $Out "Qubit-$version-windows-x64-setup.exe"
  Sign $setup
  Write-Host "Packed $setup"
} else {
  Write-Host "Inno Setup 6 not found; skipped the installer"
}
