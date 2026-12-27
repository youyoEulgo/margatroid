#requires -Version 5.1
<#
.SYNOPSIS
Build and install Margatroid for Windows x64. Run in an interactive terminal.
.DESCRIPTION
-SkipBuild uses existing release binaries and both Driver pages.
-UpdateResources replaces matching bundled resources, including local edits.
-MxcArchive accepts a local copy of the official mxc-sdk-1.3.0.tgz.
.EXAMPLE
.\install.ps1 -SkipBuild -MxcArchive .\mxc-sdk-1.3.0.tgz
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [switch]$UpdateResources,
    [ValidateNotNullOrEmpty()][string]$MxcArchive
)

$ErrorActionPreference = 'Stop'
$arch = $env:PROCESSOR_ARCHITECTURE
if ($env:PROCESSOR_ARCHITEW6432) { $arch = $env:PROCESSOR_ARCHITEW6432 }
if ($env:OS -ne 'Windows_NT' -or $arch -ne 'AMD64') {
    throw 'This installer requires Windows x64.'
}

$root = $env:MARGATROID_HOME
if ($null -eq $root) {
    if (!$env:USERPROFILE) { throw 'USERPROFILE is not set.' }
    $root = "$env:USERPROFILE\.margatroid"
}
if ($root -notmatch '^[A-Za-z]:[\\/][^:]*$') {
    throw 'MARGATROID_HOME must be an absolute local path, e.g. C:\Apps\Margatroid.'
}
$root = [IO.Path]::GetFullPath($root).TrimEnd('\')
if ($root.Length -le 2) { throw 'MARGATROID_HOME cannot be a drive root.' }
if ($MxcArchive) {
    $MxcArchive = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($MxcArchive)
}

# Check ancestors before descending. Do not treat access errors as missing files.
function Test-Entry([string]$Path, [bool]$Directory) {
    $parent = [IO.Path]::GetDirectoryName($Path)
    if ($parent -and !(Test-Entry $parent $true)) { return $false }
    try { $attributes = [IO.File]::GetAttributes($Path) }
    catch [IO.FileNotFoundException], [IO.DirectoryNotFoundException] { return $false }
    if ($attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Refusing reparse point: $Path" }
    if ($attributes.HasFlag([IO.FileAttributes]::Directory) -ne $Directory) {
        throw "Unexpected file or directory type: $Path"
    }
    return $true
}

function Assert-File([string]$Path) {
    if (!(Test-Entry $Path $false) -or [IO.FileInfo]::new($Path).Length -eq 0) {
        throw "Missing or empty file: $Path"
    }
}

function Invoke-Build([string]$Directory, [string]$Program, [string[]]$Arguments) {
    Write-Host "[$Directory] $Program $Arguments"
    Push-Location -LiteralPath $Directory
    try {
        & $Program @Arguments
        if ($LASTEXITCODE -ne 0) { throw "Build failed ($LASTEXITCODE): $Program $Arguments in $Directory" }
    } finally { Pop-Location }
}

# Plan all copies before changing the installation. Never mirror or prune user files.
$files = [Collections.Generic.List[object]]::new()
function Add-File([string]$Source, [string]$Target, [switch]$Resource) {
    if ($Resource) {
        if (!(Test-Entry $Source $false)) { throw "Missing resource: $Source" }
    } else { Assert-File $Source }
    $exists = Test-Entry $Target $false
    if ($Resource -and $exists -and !$UpdateResources) { return }
    $files.Add(@{ Source = $Source; Target = $Target; Replace = $exists })
}

function Add-Resources([string]$Source, [string]$Target) {
    if (!(Test-Entry $Source $true)) { throw "Missing resource directory: $Source" }
    [void](Test-Entry $Target $true)
    foreach ($entry in [IO.DirectoryInfo]::new($Source).GetFileSystemInfos()) {
        $dest = [IO.Path]::Combine($Target, $entry.Name)
        if ($entry -is [IO.DirectoryInfo]) { Add-Resources $entry.FullName $dest }
        else { Add-File $entry.FullName $dest -Resource }
    }
}

function Install-File([string]$Source, [string]$Target, [bool]$Replace) {
    $dir = [IO.Path]::GetDirectoryName($Target)
    if (!(Test-Entry $dir $true)) { [void][IO.Directory]::CreateDirectory($dir) }
    $stage = [IO.Path]::Combine($dir, [IO.Path]::GetRandomFileName())
    [IO.File]::Copy($Source, $stage, $false)
    try {
        [void](Test-Entry $Target $false)
        if ($Replace) { [IO.File]::Replace($stage, $Target, [NullString]::Value) }
        else { [IO.File]::Move($stage, $Target) }
    } finally { [IO.File]::Delete($stage) }
}

function Assert-Hash([string]$Path, [string]$Expected) {
    Assert-File $Path
    $actual = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
    if ($actual -ne $Expected) { throw "SHA256 mismatch for $Path (expected $Expected, got $actual)" }
}

function Prepare-Mxc([string]$Work) {
    $archive = "$Work\mxc.tgz"
    if ($MxcArchive) {
        Assert-File $MxcArchive
        [IO.File]::Copy($MxcArchive, $archive)
    } else {
        Write-Host 'Downloading Microsoft MXC 1.3.0...'
        $url = 'https://registry.npmjs.org/@microsoft/mxc-sdk/-/mxc-sdk-1.3.0.tgz'
        Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $archive -TimeoutSec 120
    }
    Assert-Hash $archive '870330d01db201fc87e3c131e40854238ad06eff2e39e7c0a5c4bba63ebc9402'
    & tar.exe -xzf $archive -C $Work package/bin/x64/wxc-exec.exe package/LICENSE.md
    if ($LASTEXITCODE -ne 0) { throw "tar.exe failed to extract MXC (exit $LASTEXITCODE)." }
    $exe = "$Work\package\bin\x64\wxc-exec.exe"
    Assert-Hash $exe '99d697f3a29b16432ed6e53b339302acb554cf7750526a9815416e4311bc1bb5'
    Add-File "$Work\package\LICENSE.md" "$root\bin\MXC-LICENSE.md"
    Add-File $exe "$root\bin\wxc-exec.exe"

    Write-Host 'Microsoft MXC may send required diagnostic data. See:'
    Write-Host 'https://github.com/microsoft/mxc/blob/v1.3.0/docs/telemetry.md'
    try { $output = (& $exe --probe) -join "`n" }
    catch { throw "Cannot run wxc-exec.exe --probe in this session: $_" }
    if ($LASTEXITCODE -ne 0) { throw "wxc-exec.exe --probe failed (exit $LASTEXITCODE): $output" }
    try { $probe = ConvertFrom-Json -InputObject $output }
    catch { throw "Invalid JSON from wxc-exec.exe --probe: $output" }
    if ($probe.tier -isnot [string] -or $probe.tier -cne 'base-container') {
        throw "wxc-exec.exe --probe requires tier base-container. Got: $output"
    }
}

[void](Test-Entry $root $true)
[void](Test-Entry "$root\workspaces" $true)
if (!$SkipBuild) {
    $oldNodeEnv = $env:NODE_ENV
    try {
        $env:NODE_ENV = 'development'
        Invoke-Build "$PSScriptRoot\ui\margatroid" bun.exe @('install', '--frozen-lockfile')
    } finally { $env:NODE_ENV = $oldNodeEnv }
    foreach ($name in 'margatroid', 'driver', 'subagent') {
        Invoke-Build "$PSScriptRoot\ui\$name" bun.exe @('run', 'build')
        Assert-File "$PSScriptRoot\ui\$name\dist\index.html"
    }
    Invoke-Build $PSScriptRoot cargo.exe @('build', '--release', '--locked', '--bins',
        '-p', 'margatroid', '-p', 'tool_plugin', '-p', 'shell-client', '-p', 'mcp-client')
}

$release = "$PSScriptRoot\target\release"
foreach ($name in 'agent-drivers', 'messages', 'wrappers', 'tools', 'skills') {
    Add-Resources "$PSScriptRoot\resources\$name" "$root\$name"
}
$driver = "$root\agent-drivers\margatroid\assistant\dev"
Add-File "$PSScriptRoot\ui\driver\dist\index.html" "$driver\ui\index.html"
Add-File "$PSScriptRoot\ui\subagent\dist\index.html" "$driver\subagent-ui\index.html"
Add-File "$release\mcp-client.exe" "$root\tools\margatroid\mcp-register\dev\bin\mcp-client.exe"
foreach ($name in 'tool_runner', 'shell-client') {
    Add-File "$release\$name.exe" "$root\bin\$name.exe"
}

Assert-File "$release\margatroid.exe"
[void](Test-Entry "$root\bin\margatroid.exe" $false)
$temp = [IO.Path]::Combine([IO.Path]::GetTempPath(), "margatroid-$([guid]::NewGuid())")
if (Test-Entry $temp $true) { throw "Temporary directory already exists: $temp" }
[void][IO.Directory]::CreateDirectory($temp)
try {
    Prepare-Mxc $temp
    # Replace the main executable last.
    Add-File "$release\margatroid.exe" "$root\bin\margatroid.exe"
    Write-Host "Installing into $root ..."
    [void][IO.Directory]::CreateDirectory("$root\workspaces")
    foreach ($file in $files) { Install-File @file }
} finally {
    if (Test-Entry $temp $true) { [IO.Directory]::Delete($temp, $true) }
}
Write-Host "Installation complete. Start: $root\bin\margatroid.exe"
