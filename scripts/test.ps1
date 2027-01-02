# Everything to check before a version, in one command, on a Windows PC: formatting, all the
# programs, all the tests, clippy. What GitHub's "Tests" does, for when it cannot run.
# It goes on after a failure and tells at the end what failed. Rigsapp may stay open: the build
# has a folder of its own, kept for the next time.
[CmdletBinding()]
param([string]$BuildDirectory = 'target\next')
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
Push-Location -LiteralPath $root
$oldTarget = $env:CARGO_TARGET_DIR
try {
    $env:CARGO_TARGET_DIR = if ([IO.Path]::IsPathRooted($BuildDirectory)) { $BuildDirectory } else { Join-Path $root $BuildDirectory }
    $logs = Join-Path $env:CARGO_TARGET_DIR 'checks'
    [IO.Directory]::CreateDirectory($logs) | Out-Null
    $steps = [ordered]@{
        'formatting' = @('fmt', '--all', '--check')
        # The setup embeds these two: built first.
        'embedded'   = @('build', '--locked', '-p', 'rigsapp-camera', '-p', 'rigsapp-fans')
        'programs'   = @('build', '--locked', '--workspace')
        'tests'      = @('test', '--locked', '--workspace', '--no-fail-fast')
        'clippy'     = @('clippy', '--locked', '--workspace', '--all-targets', '--', '-D', 'warnings')
    }
    $failed = @()
    foreach ($step in $steps.Keys) {
        $log = Join-Path $logs "$step.log"
        $start = Get-Date
        # Through cmd: Windows PowerShell takes what cargo says on its error stream for errors.
        & $env:ComSpec /d /c "cargo $($steps[$step] -join ' ') > `"$log`" 2>&1"
        $ok = $LASTEXITCODE -eq 0
        if (-not $ok) { $failed += $step }
        Write-Output ('{0,-6} {1} ({2:n0} s)' -f $(if ($ok) { 'ok' } else { 'FAILED' }), $step, ((Get-Date) - $start).TotalSeconds)
    }
    $passed = 0
    Select-String -LiteralPath (Join-Path $logs 'tests.log') -Pattern '^test result: \w+\. (\d+) passed' |
        ForEach-Object { $passed += [int]$_.Matches[0].Groups[1].Value }
    Write-Output "$passed tests passed. Logs: $logs"
    if ($failed) {
        Select-String -LiteralPath (Join-Path $logs 'tests.log') -Pattern '^test .+ \.\.\. FAILED$' | ForEach-Object { Write-Output $_.Line }
        throw "Failed: $($failed -join ', ')"
    }
} finally {
    $env:CARGO_TARGET_DIR = $oldTarget
    Pop-Location
}
