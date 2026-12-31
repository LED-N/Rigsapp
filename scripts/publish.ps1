# Publishes the version of Cargo.toml, in two commands with nothing to click:
#   publish.ps1           builds, packs and checks it, and writes its page (dist\<version>\page.md)
#   publish.ps1 -Upload   puts exactly those files online, then downloads them again and
#                         compares them: as the application does if the repository is public,
#                         with the account of `gh` otherwise
# GitHub does both for every new version (.github/workflows/tests.yml): nothing is needed from a PC.
#   -Built                the programs are in target\package already (GitHub built them just before)
#   -FromGitHub           takes there the programs GitHub built and tested for this very commit
# The commit must already be on the repository of releases.url, where the account of `gh` can write.
# The text of the page is docs\releases\<version>.md.
#
# 0.1.2 is the last signed version: the ones before accept nothing else, so it needs the PC that
# has the key. Every later release carries its three files, which those versions ask for: their
# button then brings 0.1.2, and 0.1.2 finds the newest.
[CmdletBinding()]
param([switch]$Upload, [switch]$Built, [switch]$FromGitHub)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path

function Invoke-Checked([string]$What, [scriptblock]$Command) {
    $output = & $Command
    if ($LASTEXITCODE -ne 0) { throw "$What failed" }
    $output
}

Push-Location -LiteralPath $root
try {
    $source = [IO.File]::ReadAllText((Join-Path $root 'crates\rigsapp-core\src\releases.url')).Trim()
    if ($source -notmatch '^https://github\.com/([\w.-]+/[\w.-]+)/releases/latest/download$') { throw 'Unexpected releases.url' }
    $repository = $Matches[1]
    $manifest = [IO.File]::ReadAllText((Join-Path $root 'Cargo.toml'))
    if ($manifest -notmatch '(?m)^version = "(\d+\.\d+\.\d+)"') { throw 'No version in Cargo.toml' }
    $version = $Matches[1]
    $tag = "v$version"
    # A folder per version: nothing old can be uploaded by mistake.
    $folder = Join-Path $root "dist\$version"
    $page = Join-Path $folder 'page.md'
    $done = Join-Path $folder 'commit.txt'
    $installer = "Rigsapp-$version-windows-x64.exe"
    $lastSigned = '0.1.2'
    $files = @($installer, 'models.json', 'update.json')
    $before = @("Rigsapp-$lastSigned-windows-x64.exe", 'catalog.json', 'latest.json')
    $build = Join-Path $root 'target\package'
    $publisher = Join-Path $build 'x86_64-pc-windows-msvc\release\rigsapp-publish.exe'
    if (git status --porcelain --untracked-files=no) { throw 'Commit or undo the local changes first: a release matches a commit.' }
    $commit = Invoke-Checked 'git' { git rev-parse HEAD }
    $text = [IO.File]::ReadAllText((Join-Path $root "docs\releases\$version.md"))
    if ($text -notmatch '^# (.+?)\r?\n') { throw 'The first line of the text must be its title' }
    $title = $Matches[1].Trim()
    $text = $text.Substring($Matches[0].Length).TrimStart()

    if (-not $Upload) {
        $sign = @()
        if ($version -eq $lastSigned) {
            $keys = @((Join-Path $env:APPDATA 'Rigsapp Publisher\signing-v1.dpapi'), (Join-Path $env:LOCALAPPDATA 'Rigsapp\Publisher\signing-v1.dpapi'))
            if (-not ($keys | Where-Object { Test-Path -LiteralPath $_ })) { throw "$version is signed, and this Windows account does not have the key." }
            $sign = @('--signed')
        }
        # Nothing of an earlier try.
        if (Test-Path -LiteralPath $folder) { Remove-Item -LiteralPath $folder -Recurse }
        if ($FromGitHub) {
            $run = Invoke-Checked 'Looking for the run of this commit' {
                gh api "repos/$repository/actions/workflows/tests.yml/runs?head_sha=$commit&event=push&status=success&per_page=1" --jq '.workflow_runs[0].id // empty'
            }
            if (-not $run) { throw "GitHub has not finished building and testing $commit, or something failed there." }
            $from = Join-Path $root ('target\github-' + [Guid]::NewGuid().ToString('N'))
            Invoke-Checked 'Downloading the programs' { gh run download $run --repo $repository --name programs --dir $from }
            [void][IO.Directory]::CreateDirectory($build)
            Copy-Item -Path (Join-Path $from 'target\package\*') -Destination $build -Recurse -Force
            Remove-Item -LiteralPath $from -Recurse
        } elseif (-not $Built) {
            # The release build is offline: its dependencies are fetched first.
            cargo fetch --locked --target x86_64-pc-windows-msvc
            if ($LASTEXITCODE -ne 0) { throw 'Dependencies not fetched' }
            & (Join-Path $PSScriptRoot 'release.ps1')
        }
        Invoke-Checked 'Packing' { & $publisher build (Join-Path $build 'package-input') 'devices\universal.json' $folder @sign }
        if (-not $sign) {
            foreach ($file in $before) {
                Invoke-Checked "Downloading $file of $lastSigned" { gh release download "v$lastSigned" --repo $repository --pattern $file --dir $folder }
            }
        }
        & (Join-Path $PSScriptRoot 'check-release.ps1') -Distribution $folder
    } elseif (-not (Test-Path -LiteralPath $done) -or [IO.File]::ReadAllText($done).Trim() -ne $commit) {
        throw 'Not built from this commit: run publish.ps1 without -Upload first.'
    }
    $files = @($files + $before | Select-Object -Unique)
    foreach ($file in $files) {
        if (-not (Test-Path -LiteralPath (Join-Path $folder $file) -PathType Leaf)) { throw "Missing $file" }
    }
    $hash = (Get-FileHash -LiteralPath (Join-Path $folder $installer)).Hash.ToLowerInvariant()
    $text = $text.Replace('{{repo}}', $repository).Replace('{{tag}}', $tag).Replace('{{file}}', $installer).Replace('{{sha256}}', $hash)
    $text = $text.Replace('{{download}}', "https://github.com/$repository/releases/download/$tag/$installer")
    if ($text.Contains('{{')) { throw 'Unknown {{word}} in the text' }
    [IO.File]::WriteAllText($page, $text)
    if (-not $Upload) {
        # Last: its presence says that everything before succeeded.
        [IO.File]::WriteAllText($done, $commit)
        Write-Output "$title is ready in $folder. Nothing is online. Read page.md, then run publish.ps1 -Upload."
        return
    }

    # The hashes once more: the folder may have been touched since.
    Invoke-Checked 'Package validation' { & $publisher verify $folder }
    $private = Invoke-Checked 'Reading the repository' { gh api "repos/$repository" --jq '.private' }
    # The tag names this very commit, which people may read or build.
    [void](Invoke-Checked "Finding this commit on $repository (push or merge it first)" { gh api "repos/$repository/commits/$commit" --jq '.sha' })
    $tags = @(Invoke-Checked 'Reading the releases' { gh api "repos/$repository/releases?per_page=100" --jq '.[].tag_name' })
    if ($tags -contains $tag) { throw "$tag exists already on $repository (perhaps a draft of a failed upload: delete it there first)." }
    foreach ($other in $tags) {
        if ($other -match '^v(\d+\.\d+\.\d+)$' -and [version]$Matches[1] -gt [version]$version) {
            throw "$other is newer: installed applications would no longer be offered it."
        }
    }

    # A draft until every file is there: nobody can meet half a release.
    # On the page, what follows a # is shown instead of the name of the file.
    $paths = $files | ForEach-Object {
        $path = Join-Path $folder $_
        if ($_ -in $before -and $_ -ne $installer) { "$path#For the update button of 0.1.0 and 0.1.1: $_" } else { $path }
    }
    Invoke-Checked 'Upload' { gh release create $tag --repo $repository --draft --target $commit --title $title --notes-file $page $paths }
    # Never a "pre-release": GitHub leaves those out of releases/latest, where the application looks.
    Invoke-Checked 'Publication' { gh release edit $tag --repo $repository --draft=false --prerelease=false --latest }

    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $check = Join-Path ([IO.Path]::GetTempPath()) ("rigsapp-online-" + [Guid]::NewGuid())
    [void][IO.Directory]::CreateDirectory($check)
    try {
        foreach ($file in $files) {
            $copy = Join-Path $check $file
            $same = $false
            foreach ($try in 1..6) {
                try {
                    if ($private -eq 'false') {
                        Invoke-WebRequest -UseBasicParsing -Uri "$source/$file" -OutFile $copy
                    } else {
                        gh release download --repo $repository --pattern $file --dir $check --clobber
                    }
                    $same = (Get-FileHash -LiteralPath $copy).Hash -eq (Get-FileHash -LiteralPath (Join-Path $folder $file)).Hash
                } catch { Write-Output "$file, attempt ${try}: $($_.Exception.Message)" }
                if ($same) { break }
                Start-Sleep -Seconds 10
            }
            if (-not $same) {
                gh release edit $tag --repo $repository --draft=true
                throw "$file could not be downloaded as it was uploaded: the release is a draft again, nobody sees it."
            }
        }
    } finally {
        Remove-Item -LiteralPath $check -Recurse -Force
    }
    if ($private -ne 'false') { Write-Output "$repository is private: only accounts with access see this release, and applications find no update." }
    # Whatever a retried download left: the release is online.
    $global:LASTEXITCODE = 0
    Write-Output "$title is online and downloads correctly: https://github.com/$repository/releases/tag/$tag"
} finally {
    Pop-Location
}
