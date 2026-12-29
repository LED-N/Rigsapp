# Fetch the official PawnIO setup embedded in rigsapp-setup.exe, and check it.
# See third_party\pawnio\README.md.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$name = 'PawnIO_setup.exe'
$setup = Join-Path $root "third_party\pawnio\$name"
$expected = (Get-Content -LiteralPath (Join-Path $root 'crates\rigsapp-release\src\pawnio.sha256') -Raw).Trim()
if (-not (Test-Path -LiteralPath $setup -PathType Leaf)) {
    $partial = "$setup.part"
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Invoke-WebRequest -UseBasicParsing -Uri "https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/$name" -OutFile $partial
    if ((Get-FileHash -LiteralPath $partial -Algorithm SHA256).Hash -ne $expected) {
        Remove-Item -LiteralPath $partial
        throw 'The PawnIO setup differs from the reviewed one'
    }
    Move-Item -LiteralPath $partial -Destination $setup
}
if ((Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash -ne $expected) { throw "Unexpected content: $setup" }
Write-Output "PawnIO setup ready: $name"
