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
Copy-Item packaging/windows-npm.mjs $dir
Push-Location $dir
try {
    npm.cmd install --offline --ignore-scripts --no-audit --no-fund @packages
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
