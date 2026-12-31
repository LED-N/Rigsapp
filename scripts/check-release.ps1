# Rehearse a release without touching HKCU, the Start menu, or any running service.
[CmdletBinding()]
param(
    [string]$BuildDirectory = "target\package",
    [string]$Distribution = "dist"
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
Push-Location -LiteralPath $root
try {
    $publisher = (Resolve-Path -LiteralPath (Join-Path $BuildDirectory 'x86_64-pc-windows-msvc\release\rigsapp-publish.exe')).Path
    $public = (Resolve-Path -LiteralPath $Distribution).Path
    & $publisher verify $public
    if ($LASTEXITCODE -ne 0) { throw 'Incomplete distribution' }
    $stub = (Resolve-Path -LiteralPath (Join-Path $BuildDirectory 'package-input\rigsapp-setup.exe')).Path
    $version = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($stub).ProductVersion
    if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Invalid version' }
    $name = "Rigsapp-$version-windows-x64.exe"
    $installer = Join-Path $public $name
    if (-not (Test-Path -LiteralPath $installer -PathType Leaf)) { throw 'Use the publisher for this version' }
    $self = Start-Process -FilePath $installer -ArgumentList '--verify' -PassThru -WindowStyle Hidden -Wait
    if ($self.ExitCode -ne 0) { throw 'Installer self-verification failed' }

    $work = (Resolve-Path -LiteralPath 'target').Path
    if ((Get-Item -LiteralPath $work).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected target junction' }
    $test = New-Item -ItemType Directory -Path (Join-Path $work ('release-test-' + [Guid]::NewGuid().ToString('N')))
    $landing = Join-Path $test.FullName 'Local app data'
    & $publisher stage $public $landing
    if ($LASTEXITCODE -ne 0) { throw 'Extraction failed' }
    $folder = (Resolve-Path -LiteralPath (Join-Path $landing "versions\$version")).Path
    if ($folder -ne (Join-Path $test.FullName "Local app data\versions\$version")) { throw 'Unexpected extraction path' }
    $expected = @('Rigsapp.exe','rigsapp-cli.exe','rigsapp-pad.exe','rigsapp-service.exe','rigsapp-setup.exe','Guide.md','NOTICES.txt','release.json')
    if (Compare-Object $expected (Get-ChildItem -LiteralPath $folder -Force).Name) { throw 'Unexpected package contents' }
    $inputDirectory = Join-Path $BuildDirectory 'package-input'
    foreach ($file in $expected) {
        if ($file -eq 'release.json') { continue }
        $installed = Join-Path $folder $file
        if ((Get-FileHash -LiteralPath $installed).Hash -ne (Get-FileHash -LiteralPath (Join-Path $inputDirectory $file)).Hash) {
            throw "Package differs from build for $file"
        }
    }
    # Use the extracted binaries, not a local cargo build or the running service.
    # Exercise first-use defaults and paths with spaces and non-ASCII characters.
    $cli = Join-Path $folder 'rigsapp-cli.exe'
    $pad = Join-Path $folder 'rigsapp-pad.exe'
    $oldRoaming, $oldLocal = $env:APPDATA, $env:LOCALAPPDATA
    try {
        $env:APPDATA = (New-Item -ItemType Directory -Path (Join-Path $test.FullName ('Profil ' + [char]0xE9 + 'l' + [char]0xE8 + 've'))).FullName
        $env:LOCALAPPDATA = (New-Item -ItemType Directory -Path (Join-Path $test.FullName 'Local settings')).FullName
        $models = Get-Content -LiteralPath (Join-Path $public 'models.json') -Raw -Encoding UTF8 | ConvertFrom-Json
        $catalog = ($models.payload | ConvertFrom-Json).content
        $summary = & $cli catalog
        if ($LASTEXITCODE -ne 0 -or $summary -notmatch "^Catalog revision $($catalog.revision) .+ $($catalog.models.Count) published or bundled definitions$") {
            throw 'Unexpected built-in catalog'
        }
        $presets = (& $cli audio presets) -join [Environment]::NewLine
        if ($LASTEXITCODE -ne 0 -or $presets -notmatch '(?m)^  voice-clean\s' -or $presets -notmatch 'none yet:') {
            throw 'Missing built-in preset or unexpected personal audio configuration'
        }
        $values = (& $cli controllers defaults) -join [Environment]::NewLine
        if ($LASTEXITCODE -ne 0) { throw 'No default controller settings' }
        $prefs = $values | ConvertFrom-Json
        if ($prefs.enabled -ne $false -or $prefs.priority -ne 'steam' -or $prefs.family -ne 'all' -or @($prefs.games.PSObject.Properties | ForEach-Object Name).Count) {
            throw 'Unexpected first-use controller preferences'
        }
        $settings = Join-Path $test.FullName 'Gamepad profile.json'
        [IO.File]::WriteAllText($settings, $values, [Text.UTF8Encoding]::new($false))
        $checked = & $cli controllers check $settings
        if ($LASTEXITCODE -ne 0 -or $checked -notmatch 'Valid controller preferences \(0 games\)') { throw 'Invalid default profile' }
        $flags = & $pad --environment | ConvertFrom-Json
        if ($LASTEXITCODE -ne 0 -or $flags.Count -ne 3 -or @($flags | Where-Object { $_ -isnot [bool] }).Count) {
            throw 'Controller helper unavailable'
        }
        $credits = (& $pad --licenses) -join [Environment]::NewLine
        if ($LASTEXITCODE -ne 0 -or $credits -notmatch 'SteamlessController' -or $credits -notmatch 'ViGEmClient') { throw 'Missing controller credits' }
        $json = (& $cli diagnostic) -join [Environment]::NewLine
        if ($LASTEXITCODE -ne 0) { throw 'Could not produce offline report' }
        $report = $json | ConvertFrom-Json
        if ($report.schema -ne 1 -or $report.version -ne $version -or $report.architecture -ne 'x86_64' -or
            (Compare-Object @('schema','version','architecture','devices') $report.PSObject.Properties.Name)) {
            throw 'Unexpected offline report format'
        }
        $fields = @('kind','usb','collections','support','verified','capabilities')
        foreach ($device in $report.devices) {
            if (@($device.PSObject.Properties.Name | Where-Object { $_ -notin $fields }).Count -or
                ($device.usb -and $device.usb -cnotmatch '^[0-9A-F]{4}:[0-9A-F]{4}$') -or
                $device.verified -isnot [bool] -or $device.kind -notmatch '^[a-z+]+$' -or $device.support -notmatch '^[a-z-]+$') {
                throw 'Unexpected field in offline report'
            }
        }
        if ($json -match '(?i)[a-z]:\\\\|\.exe|serial|\\users\\|@') { throw 'Unexpected identifying information in offline report' }
        # Turned off in Settings: nothing is contacted.
        $updates = New-Item -ItemType Directory -Path (Join-Path $env:LOCALAPPDATA 'Rigsapp\updates')
        [IO.File]::WriteAllText((Join-Path $updates.FullName 'source.json'), '{"server":"","automatic":false}', [Text.UTF8Encoding]::new($false))
        $offline = Start-Process -FilePath (Join-Path $folder 'rigsapp-setup.exe') -ArgumentList '--check-automatic' -PassThru -WindowStyle Hidden -Wait
        if ($offline.ExitCode -ne 0 -or @(Get-ChildItem -LiteralPath $updates.FullName -Force).Count -ne 1 -or
            (Test-Path -LiteralPath (Join-Path $env:APPDATA 'Rigsapp\controllers.json'))) { throw 'Updates turned off should contact nothing' }
        Write-Output "Verified empty settings, $($catalog.models.Count) models, audio defaults, controller defaults and helper, $($report.devices.Count) sanitized entries and offline updates."
    } finally {
        $env:APPDATA, $env:LOCALAPPDATA = $oldRoaming, $oldLocal
    }

    $guide = Join-Path $folder 'Guide.md'
    $stamp = (Get-Item -LiteralPath $guide).LastWriteTimeUtc
    $original = (Get-FileHash -LiteralPath $guide).Hash
    & $publisher stage $public $landing
    if ($LASTEXITCODE -ne 0 -or (Get-Item -LiteralPath $guide).LastWriteTimeUtc -ne $stamp) { throw 'Reinstallation changed a valid file' }
    Rename-Item -LiteralPath $guide -NewName 'Original.md'
    & $publisher stage $public $landing
    if ($LASTEXITCODE -ne 0 -or (Get-FileHash -LiteralPath $guide).Hash -ne $original) { throw 'Repair failed' }
    if ((Get-FileHash -LiteralPath (Join-Path $folder 'Original.md')).Hash -ne $original) { throw 'Unexpected deletion' }

    # Refusals are expected here. Never execute the modified test files.
    $PSNativeCommandUseErrorActionPreference = $false
    # Windows PowerShell stops at what a program says on a redirected error stream.
    $ErrorActionPreference = 'Continue'
    [IO.File]::AppendAllText($guide, ' Local changes')
    $modified = (Get-FileHash -LiteralPath $guide).Hash
    & $publisher stage $public $landing 2> (Join-Path $test.FullName 'changed-file.log')
    if ($LASTEXITCODE -eq 0 -or (Get-FileHash -LiteralPath $guide).Hash -ne $modified) { throw 'User edit was not protected' }
    $incomplete = New-Item -ItemType Directory -Path (Join-Path $test.FullName 'incomplete')
    foreach ($file in Get-ChildItem -LiteralPath $public -File) {
        Copy-Item -LiteralPath $file.FullName -Destination $incomplete.FullName
    }
    $stream = [IO.File]::OpenWrite((Join-Path $incomplete.FullName $name))
    try { $stream.SetLength($stream.Length - 1) } finally { $stream.Dispose() }
    & $publisher verify $incomplete.FullName 2> (Join-Path $test.FullName 'truncated.log')
    if ($LASTEXITCODE -eq 0) { throw 'Partial download accepted' }
    # This refusal was the last program: GitHub would take its exit code for the one of the script.
    $global:LASTEXITCODE = 0
    Write-Output 'Verified installer, file list, byte identity, repeat install, repair, local edits and truncated download.'
    Write-Output "Test files under $($test.FullName)"
    Get-FileHash -LiteralPath $installer
} finally {
    Pop-Location
}
