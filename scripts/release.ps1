# Windows x64 publisher build. The private key never enters the repository.
[CmdletBinding()]
param(
    [switch]$UseExistingBuild,
    [string]$BuildDirectory = "target\package",
    [string]$Destination = "dist"
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
Push-Location -LiteralPath $root
$oldTarget = $env:CARGO_TARGET_DIR
$oldFlags = $env:CARGO_ENCODED_RUSTFLAGS
try {
    # Writes the licences at the end: missing, better known before a long build.
    if (-not (Get-Command node -ErrorAction SilentlyContinue)) { throw 'Node.js is needed to write NOTICES.txt' }
    & (Join-Path $PSScriptRoot 'vb-cable.ps1')
    & (Join-Path $PSScriptRoot 'pawnio.ps1')
    $triple = "x86_64-pc-windows-msvc"
    $env:CARGO_TARGET_DIR = if ([IO.Path]::IsPathRooted($BuildDirectory)) { $BuildDirectory } else { Join-Path $root $BuildDirectory }
    $env:CARGO_ENCODED_RUSTFLAGS = (@('-C','target-feature=+crt-static',"--remap-path-prefix=$root=/rigsapp","--remap-path-prefix=$env:USERPROFILE=/user") -join [char]31)
    if (-not $UseExistingBuild) {
        # First: the setup embeds them.
        cargo build --release -p rigsapp-camera -p rigsapp-fans --target $triple --frozen
        if ($LASTEXITCODE -ne 0) { throw 'Camera module or fan helper build failed' }
        cargo build --release --workspace --target $triple --frozen
        if ($LASTEXITCODE -ne 0) { throw 'Release build failed' }
    }
    $source = Join-Path $env:CARGO_TARGET_DIR "$triple\release"
    $publisher = Join-Path $source 'rigsapp-publish.exe'
    $inputDirectory = Join-Path $env:CARGO_TARGET_DIR "package-input"
    [IO.Directory]::CreateDirectory($inputDirectory) | Out-Null
    foreach ($file in @('Rigsapp.exe','rigsapp-service.exe','rigsapp-cli.exe','rigsapp-pad.exe','rigsapp-setup.exe')) {
        $binary = Join-Path $source $file
        $version = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($binary).ProductVersion
        if (-not $version) { throw "Missing version for $file" }
        if ($file -eq 'Rigsapp.exe') { $packageVersion = $version }
        if ($version -ne $packageVersion) { throw "Inconsistent version for $file" }
        Copy-Item -LiteralPath $binary -Destination (Join-Path $inputDirectory $file) -Force
    }
    Copy-Item -LiteralPath 'docs\guide.md' -Destination (Join-Path $inputDirectory 'Guide.md') -Force
    node 'scripts\notices.js' (Join-Path $inputDirectory 'NOTICES.txt') --check-files
    if ($LASTEXITCODE -ne 0) { throw 'Notices failed' }
    & $publisher build $inputDirectory 'devices\universal.json' $Destination
    if ($LASTEXITCODE -ne 0) { throw 'Signing failed' }
    & $publisher verify $Destination
    if ($LASTEXITCODE -ne 0) { throw 'Package validation failed' }
} finally {
    $env:CARGO_TARGET_DIR = $oldTarget
    $env:CARGO_ENCODED_RUSTFLAGS = $oldFlags
    Pop-Location
}
