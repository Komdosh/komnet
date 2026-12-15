# Exercise both first install and replacement using the actual release archive.
param([Parameter(Mandatory)][string]$Arch)
$ErrorActionPreference = 'Stop'
$root = Join-Path $env:RUNNER_TEMP "komnet test $([guid]::NewGuid())"
$env:KOMNET_HOME = Join-Path $root 'private home'
$env:APPDATA = Join-Path $root 'AppData'
$env:GIT_CONFIG_GLOBAL = 'NUL'
$env:GIT_CONFIG_NOSYSTEM = '1'
$env:GIT_ALLOW_PROTOCOL = 'file'
$env:GIT_AUTHOR_NAME = $env:GIT_COMMITTER_NAME = 'Komnet test'
$env:GIT_AUTHOR_EMAIL = $env:GIT_COMMITTER_EMAIL = 'test@komnet.invalid'
$bin = Join-Path $root 'Program Files\Komnet'
$exe = Join-Path $bin 'komnet.exe'
$manifest = Get-Content "dist-bin/windows-$Arch.json" -Raw | ConvertFrom-Json
$sums = 'dist-bin/SHA256SUMS'
"$($manifest.digest)  $($manifest.file)" | Set-Content $sums -Encoding ascii
$install = @{Version=$manifest.version; SourceDirectory=(Resolve-Path dist-bin).Path; InstallDir=$bin; NoPath=$true}
function Invoke-Komnet {
    Write-Host "Running komnet $args"
    $out = & $exe @args
    if ($LASTEXITCODE -ne 0) { throw "Failed to run komnet $args" }
    return $out
}
try {
    & ./install.ps1 @install
    & ./install.ps1 @install
    $hash = (Get-FileHash $exe).Hash
    "$('0' * 64)  $($manifest.file)" | Set-Content $sums -Encoding ascii
    try {
        & ./install.ps1 @install
        throw 'Corrupt checksum accepted'
    } catch {
        if ($_.Exception.Message -notlike 'Checksum verification failed*') { throw }
    }
    if ((Get-FileHash $exe).Hash -ne $hash) { throw 'Changed the installed binary on failure' }
    $repo = Join-Path $root 'private transport.git'
    & git init --quiet --bare --initial-branch=main $repo
    if ($LASTEXITCODE -ne 0) { throw 'Git init failed' }
    Invoke-Komnet init --repo $repo --network sample --agent test
    Invoke-Komnet daemon install
    $status = Invoke-Komnet daemon status --json | ConvertFrom-Json
    if (!$status.running -or !$status.serviceInstalled -or $status.supervisor -ne 'startup') { throw 'Startup install failed' }
    $shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut($status.unit)
    if ($shortcut.TargetPath -ne $exe -or $shortcut.Arguments -ne '"daemon" "start"') { throw 'Invalid shortcut' }
    Invoke-Komnet daemon uninstall
    if (Test-Path $status.unit) { throw 'Startup shortcut was not removed' }
    Invoke-Komnet daemon stop
    Invoke-Komnet daemon start
    if ((Invoke-Komnet status --json | ConvertFrom-Json).mode -ne 'daemon') { throw 'Daemon not selected' }
    Invoke-Komnet daemon stop
} finally {
    if (Test-Path $exe) { & $exe daemon stop }
    if (Test-Path $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
