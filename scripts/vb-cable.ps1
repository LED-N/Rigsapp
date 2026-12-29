# Fetch the official VB-CABLE package embedded in rigsapp-setup.exe, and check it.
# See third_party\vb-cable\README.md for the conditions of its distribution.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$name = 'VBCABLE_Driver_Pack46.zip'
$archive = Join-Path $root "third_party\vb-cable\$name"
$expected = (Get-Content -LiteralPath (Join-Path $root 'crates\rigsapp-release\src\vb-cable.sha256') -Raw).Trim()
if (-not (Test-Path -LiteralPath $archive -PathType Leaf)) {
    $partial = "$archive.part"
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Invoke-WebRequest -UseBasicParsing -Uri "https://download.vb-audio.com/Download_CABLE/$name" -OutFile $partial
    if ((Get-FileHash -LiteralPath $partial -Algorithm SHA256).Hash -ne $expected) {
        Remove-Item -LiteralPath $partial
        throw 'The VB-CABLE package differs from the reviewed one'
    }
    Move-Item -LiteralPath $partial -Destination $archive
}
if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $expected) { throw "Unexpected content: $archive" }
Write-Output "VB-CABLE package ready: $name"
