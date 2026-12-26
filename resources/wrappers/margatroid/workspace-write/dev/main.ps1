# Windows PowerShell 5.1. stdout is reserved for the worker protocol.
$ErrorActionPreference = 'Stop'
if ($args.Count -ne 2 -or $args[1] -ne '--margatroid-tool-worker') {
    throw 'Expected a worker executable and its worker flag.'
}
$worker = $args[0]
$bin = Join-Path $env:MARGATROID_HOME 'bin'
$landstrip = Join-Path $bin 'landstrip.exe'
if (!(Test-Path -LiteralPath $landstrip -PathType Leaf) -or
    (& $landstrip --version) -ne 'landstrip 0.22.5' -or $LASTEXITCODE -ne 0) {
    throw 'This wrapper requires Landstrip 0.22.5 for Windows.'
}
$tools = Join-Path $env:MARGATROID_HOME 'tools'
$policy = @{
    filesystem = @{
        allowRead = @('.', $worker, $bin, $tools)
        allowWrite = @('.')
    }
    network = @{ allowNetwork = $true; allowLocalBinding = $false }
    windows = @{ appContainerMode = 'lpac'; allowLoopback = $false; allowAdditiveGrants = $false }
}
# This directory belongs to the host task and is removed after job cleanup.
$policyFile = Join-Path $env:MARGATROID_TASK_TEMP 'windows-policy.json'
[IO.File]::WriteAllText($policyFile, ($policy | ConvertTo-Json -Depth 4), [Text.UTF8Encoding]::new($false))
$env:PATH = "$bin;$env:PATH"
& $landstrip run -p $policyFile -- $worker '--margatroid-tool-worker'
exit $LASTEXITCODE
