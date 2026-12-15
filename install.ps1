# Install the native Komnet client for this user. No elevation or daemon changes.
[CmdletBinding()]
param(
    [string]$Version = 'latest',
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs\Komnet'),
    [string]$SourceDirectory,
    [switch]$NoPath
)
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'Use install.sh on Unix systems.' }
$cpu = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
$arch = switch ($cpu) {
    'AMD64' { 'x64' }
    'ARM64' { 'arm64' }
    default { throw "Unsupported Windows architecture $cpu" }
}
$git = & git.exe --version
if ($LASTEXITCODE -ne 0 -or $git -notmatch 'git version (\d+\.\d+\.\d+)' -or [version]$Matches[1] -lt [version]'2.42.0') {
    throw 'Install Git for Windows 2.42 or later first.'
}
$repo = 'Komdosh/komnet'
if ($Version -eq 'latest') {
    if ($SourceDirectory) { throw 'Specify -Version for an offline installation.' }
    $Version = (Invoke-RestMethod "https://api.github.com/repos/$repo/releases/latest").tag_name
}
if ($Version -cnotmatch '^v?([0-9]+\.[0-9]+\.[0-9]+)$') { throw 'Invalid version' }
$Version = $Matches[1]
$name = "komnet-v$Version-windows-$arch.tar.gz"
$InstallDir = [IO.Path]::GetFullPath($InstallDir)
[void][IO.Directory]::CreateDirectory($InstallDir)
$work = Join-Path $InstallDir ([guid]::NewGuid().ToString())
[void][IO.Directory]::CreateDirectory($work)
try {
    foreach ($asset in @($name, 'SHA256SUMS')) {
        $dest = Join-Path $work $asset
        if ($SourceDirectory) {
            Copy-Item -LiteralPath (Join-Path $SourceDirectory $asset) -Destination $dest
        } else {
            Invoke-WebRequest -UseBasicParsing "https://github.com/$repo/releases/download/v$Version/$asset" -OutFile $dest
        }
    }
    $archive = Join-Path $work $name
    $pattern = '^([a-fA-F0-9]{64})  ' + [regex]::Escape($name) + '$'
    $entries = @(Get-Content -LiteralPath (Join-Path $work 'SHA256SUMS') | Where-Object { $_ -cmatch $pattern })
    if ($entries.Count -ne 1 -or $entries[0].Substring(0,64) -ne (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash) {
        throw "Checksum verification failed for $name"
    }
    $files = @(& tar.exe -tzf $archive)
    if ($LASTEXITCODE -ne 0 -or $files.Count -ne 1 -or $files[0] -cne 'komnet.exe') { throw 'Unexpected archive contents' }
    & tar.exe -xzf $archive -C $work komnet.exe
    if ($LASTEXITCODE -ne 0) { throw 'Could not extract komnet.exe' }
    $binary = Join-Path $work 'komnet.exe'
    $actual = & $binary --version
    if ($LASTEXITCODE -ne 0 -or $actual -ne $Version) { throw 'Unexpected executable version' }
    $path = Join-Path $InstallDir 'komnet.exe'
    if ([IO.File]::Exists($path)) {
        [IO.File]::Replace($binary, $path, (Join-Path $work 'previous.exe'))
    } else {
        [IO.File]::Move($binary, $path)
    }
    if (-not $NoPath) {
        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        if (($userPath -split ';') -notcontains $InstallDir) {
            [Environment]::SetEnvironmentVariable('Path', ("$InstallDir;$userPath").TrimEnd(';'), 'User')
        }
        if (($env:Path -split ';') -notcontains $InstallDir) { $env:Path = "$InstallDir;$env:Path" }
    }
    Write-Output "Installed Komnet $Version at $path"
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
