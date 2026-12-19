# SPDX-License-Identifier: GPL-3.0-or-later
<#
.SYNOPSIS
Build Wakeline for Windows and package it (release.yml runs it on Windows
x64 and arm64):
  dist\wakeline-windows-ARCH.zip           the portable folder
  dist\wakeline-windows-ARCH-setup.exe     the installer (-Installer)

.DESCRIPTION
Needs Rust with the MSVC target and Visual Studio's C++ build tools; for
arm64 also clang-cl (LLVM), which the TLS library's assembly needs; for
-Installer, Inno Setup 6 (ISCC.exe). The licence notices must be in
dist\THIRD-PARTY-LICENSES.txt first (scripts/notices.sh writes them).

.EXAMPLE
pwsh -File scripts/package-windows.ps1 -Arch x86_64 -Installer
#>
param(
    [ValidateSet('x86_64', 'aarch64')]
    [string]$Arch = 'x86_64',
    [switch]$Installer
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Set-Location (Join-Path $PSScriptRoot '..')

function Invoke-Checked {
    param([string]$Program, [string[]]$Arguments)
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program exited with $LASTEXITCODE" }
}

$target = "$Arch-pc-windows-msvc"
$innoArch = @{ x86_64 = 'x64'; aarch64 = 'arm64' }[$Arch]
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$notices = 'dist\THIRD-PARTY-LICENSES.txt'
if (-not (Test-Path $notices)) { throw "no $notices`: run scripts/notices.sh $notices first" }

Invoke-Checked cargo @('build', '--profile', 'dist', '--locked', '--target', $target, '--bin', 'wakeline', '--bin', 'wakeline-server')

$name = "wakeline-windows-$Arch"
$stage = Join-Path 'dist' $name
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Path $stage | Out-Null
Copy-Item "target\$target\dist\wakeline.exe", "target\$target\dist\wakeline-server.exe" $stage
Copy-Item README.md (Join-Path $stage 'README.md')
Copy-Item LICENSE (Join-Path $stage 'LICENSE.txt')
Copy-Item $notices (Join-Path $stage 'THIRD-PARTY-LICENSES.txt')

$zip = "dist\$name.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path $stage -DestinationPath $zip
Write-Host "wrote $zip"

if ($Installer) {
    # On PATH, or where its installer (and choco's) puts it. No property of a
    # missing command is read: strict mode stops on that.
    $onPath = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    $iscc = @(
        $(if ($onPath) { $onPath.Source }),
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "${env:ProgramFiles}\Inno Setup 6\ISCC.exe",
        "${env:LOCALAPPDATA}\Programs\Inno Setup 6\ISCC.exe"
    ) | Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -First 1
    if (-not $iscc) { throw 'needs Inno Setup 6 (ISCC.exe): choco install innosetup' }
    $parts = ($version -split '[-+]')[0] -split '\.'
    $numeric = "$($parts[0]).$($parts[1]).$($parts[2]).0"
    $root = (Get-Location).Path
    Invoke-Checked $iscc @(
        "/DAppVersion=$version", "/DAppNumericVersion=$numeric", "/DTargetArch=$innoArch",
        "/DSourceDir=$root\$stage", "/DOutputDir=$root\dist", "/DOutputName=$name-setup",
        'packaging\windows\wakeline.iss')
    Write-Host "wrote dist\$name-setup.exe"
}
Remove-Item -Recurse -Force $stage
