$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$packages = @(Get-ChildItem dist-bin/npm/*.tgz | ForEach-Object { $_.FullName })
if ($packages.Count -ne 6) { throw 'Expected five libraries and a matching platform package' }
$dir = New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP "npm test $([guid]::NewGuid())")
$env:KOMNET_HOME = Join-Path $dir 'test home'
$env:GIT_CONFIG_GLOBAL = 'NUL'
$env:GIT_CONFIG_NOSYSTEM = '1'
$env:GIT_ALLOW_PROTOCOL = 'file'
$env:GIT_AUTHOR_NAME = $env:GIT_COMMITTER_NAME = 'Komnet test'
$env:GIT_AUTHOR_EMAIL = $env:GIT_COMMITTER_EMAIL = 'test@komnet.invalid'
Copy-Item crates/node/interop/windows.test.inc (Join-Path $dir 'windows-npm.mjs')
Push-Location $dir
try {
    # Only third-party SDK dependencies may come from the public registry.
    npm.cmd install --include=optional --ignore-scripts --no-audit --no-fund @packages
    $lock = Get-Content package-lock.json -Raw | ConvertFrom-Json -AsHashtable
    foreach ($lib in @("komnet","@komnet/protocol","@komnet/core","@komnet/daemon","@komnet/mcp","@komnet/komnet-win32-$env:ARCH")) {
        $resolved = $lock.packages."node_modules/$lib".resolved
        if ($resolved -notlike 'file:*.tgz') { throw "Expected a staged tarball for $lib" }
    }
    $cli = './node_modules/.bin/komnet.cmd'
    $version = (Get-Content 'node_modules/komnet/package.json' -Raw | ConvertFrom-Json).version
    if ((& $cli --version) -ne $version) { throw 'Wrong CLI version' }
    git init --quiet --bare --initial-branch=main transport.git
    & $cli init --network sample --repo transport.git --agent test
    & $cli daemon start
    try {
        node windows-npm.mjs
    } finally {
        & $cli daemon stop
    }
} finally {
    Pop-Location
    Remove-Item -LiteralPath $dir -Force -Recurse
}
