#requires -Version 7.0
# pwsh -File tools/build.ps1 [-BloodPath C:\Blood\bin\blood.exe] [-CorePath C:\Xray\xray.exe]
# An optional Xray release (recommended 26.12.22) must have LICENSE beside it.
[CmdletBinding()]
param(
    [string] $CorePath,
    [string] $BloodPath = $env:BLOOD_EXE,
    [switch] $StockRenderer
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$desktop = Join-Path $root 'desktop'
$dist = Join-Path $root 'dist'
$target = Join-Path $root 'target'
$stage = Join-Path $target 'mimo-blood'
$triple = 'x86_64-pc-windows-msvc'
$release = Join-Path $target "$triple\release"

function Confirm-MimoDirectory([string] $Path) {
    $dir = [IO.Directory]::CreateDirectory($Path)
    if ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "Refusing to write through a linked directory: $Path"
    }
}

function Confirm-MimoFile([string] $Path) {
    $file = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if ($file -and ($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint))) {
        throw "Expected a regular file: $Path"
    }
}

function Publish-MimoArtifact([string] $Source, [string] $Destination) {
    # Replace the generated name instead of truncating a possible hard link.
    $pending = Join-Path (Split-Path -Parent $Destination) ([IO.Path]::GetRandomFileName())
    [IO.File]::Copy($Source, $pending, $false)
    try { [IO.File]::Move($pending, $Destination, $true) }
    finally { if (Test-Path -LiteralPath $pending) { Remove-Item -LiteralPath $pending } }
}

function Find-MimoTool([string] $Name, [string] $Fallback) {
    $app = Get-Command -Name $Name -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($app) { return $app.Source }
    if ($Fallback -and (Test-Path -LiteralPath $Fallback -PathType Leaf)) { return $Fallback }
    throw "Missing build tool: $Name"
}

if (-not $IsWindows) { throw 'Use sh tools/build.sh on macOS or Linux.' }
foreach ($required in 'Cargo.lock', 'desktop\package.blood', 'desktop\package.lock') {
    if (-not (Test-Path -LiteralPath (Join-Path $root $required) -PathType Leaf)) {
        throw "Missing project file: $required"
    }
}
$cargo = Find-MimoTool 'cargo.exe' "$HOME\.cargo\bin\cargo.exe"
$localBlood = Join-Path $root '.tools\0.0.30\bin\blood.exe'
$useLocal = -not $BloodPath -and (Test-Path -LiteralPath $localBlood -PathType Leaf)
$blood = if ($useLocal) { Find-MimoTool $localBlood } elseif ($BloodPath) { Find-MimoTool $BloodPath } else {
    Find-MimoTool 'blood.exe' "$env:LOCALAPPDATA\Programs\Blood\bin\blood.exe"
}
$clang = if ($env:BLOOD_CC) { Find-MimoTool $env:BLOOD_CC } else {
    Find-MimoTool 'clang.exe' "$env:ProgramFiles\LLVM\bin\clang.exe"
}
$toolchain = @()
$rustup = Join-Path (Split-Path -Parent $cargo) 'rustup.exe'
if (-not $env:RUSTUP_TOOLCHAIN -and (Test-Path -LiteralPath $rustup -PathType Leaf)) {
    if ((& $rustup toolchain list) -match "^1\.93\.0-$triple\b") {
        $toolchain = @('+1.93.0')
    }
}

foreach ($dir in $desktop, "$desktop\lib", $dist, $target, "$target\$triple", $release, $stage) {
    Confirm-MimoDirectory $dir
}
foreach ($file in "$desktop\lib\mimo.lib", "$dist\MimoTrip.exe", "$dist\mimo-lite.exe", "$stage\MimoTrip-ui.exe", "$dist\MimoTrip-ui.exe", "$release\mimo-tray.exe") {
    Confirm-MimoFile $file
}

# Resolve optional inputs relative to the caller. Never run or replace a supplied core.
$copies = @{}
if ($CorePath) {
    $core = Get-Item -LiteralPath $CorePath
    if ($core.PSIsContainer -or $core.Length -eq 0) { throw 'CorePath must be the path to xray.exe.' }
    $license = Get-Item -LiteralPath (Join-Path $core.DirectoryName 'LICENSE')
    if ($license.PSIsContainer -or $license.Length -eq 0) { throw 'Missing Xray LICENSE.' }
    Confirm-MimoDirectory "$dist\cores"
    foreach ($name in 'LICENSE', 'xray.exe') {
        $src = if ($name -eq 'LICENSE') { $license.FullName } else { $core.FullName }
        $dst = Join-Path "$dist\cores" $name
        Confirm-MimoFile $src
        Confirm-MimoFile $dst
        if (Test-Path -LiteralPath $dst) {
            if ((Get-FileHash -LiteralPath $src).Hash -ne (Get-FileHash -LiteralPath $dst).Hash) {
                throw "Existing core or license differs. Move it aside first: $dst"
            }
        } else {
            $copies[$dst] = $src
        }
    }
}

if ($env:VSCMD_ARG_TGT_ARCH -notin 'x64', 'amd64' -or -not $env:LIB) {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if ($LASTEXITCODE -ne 0 -or -not $vs) { throw 'Install Visual Studio C++ Build Tools and a Windows SDK.' }
    & (Join-Path $vs 'Common7\Tools\Launch-VsDevShell.ps1') -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
    if (-not $env:LIB) { throw 'The Visual Studio x64 shell failed to initialize.' }
}

$previousToolchain = $env:BLOOD_TOOLCHAIN
$previousCC = $env:BLOOD_CC
$previousLink = $env:_LINK_
Push-Location -LiteralPath $root
try {
    if ($useLocal) { $env:BLOOD_TOOLCHAIN = "local" }
    $env:BLOOD_CC = $clang
    $version = & $blood --version
    if ($LASTEXITCODE -ne 0 -or $version -notmatch '^blood 0\.0\.30(\s|$)') { throw 'Blood 0.0.30 is required.' }
    & $cargo @toolchain build --locked --release --target $triple --target-dir $target --lib --bin mimo-lite
    if ($LASTEXITCODE -ne 0) { throw 'Rust build failed.' }
    Publish-MimoArtifact "$release\mimo.lib" "$desktop\lib\mimo.lib"
    Set-Location -LiteralPath $desktop
    & rc.exe /nologo /i "$root\assets" /fo "lib\app.res" "$root\assets\app.rc"
    if ($LASTEXITCODE -ne 0) { throw 'Windows icon resource build failed.' }
    & $cargo @toolchain rustc --locked --release --target $triple --target-dir $target --bin mimo-tray -- -C "link-arg=$desktop\lib\app.res"
    if ($LASTEXITCODE -ne 0) { throw 'Tray build failed' }
    $env:_LINK_ = "$previousLink `"$desktop\lib\app.res`""
    if ($StockRenderer) {
        & $blood build --release -o "$stage\MimoTrip-ui.exe"
    } else {
        $workspace = Join-Path $target 'mimo-render'
        Confirm-MimoDirectory $workspace
        & python -I -B "$root\tools\win-render\prepare.py" --out $workspace --compiler $blood --exe "$stage\MimoTrip-ui.exe"
    }
    if ($LASTEXITCODE -ne 0) { throw 'Blood build failed.' }
    Publish-MimoArtifact "$stage\MimoTrip-ui.exe" "$dist\MimoTrip-ui.exe"
    Publish-MimoArtifact "$release\mimo-tray.exe" "$dist\MimoTrip.exe"
    Publish-MimoArtifact "$release\mimo-lite.exe" "$dist\mimo-lite.exe"
    foreach ($dst in $copies.Keys) { [IO.File]::Copy($copies[$dst], $dst, $false) }
    Write-Host "Built MimoTrip.exe, MimoTrip-ui.exe and mimo-lite.exe in $dist"
} finally {
    Pop-Location
    $env:BLOOD_TOOLCHAIN = $previousToolchain
    $env:BLOOD_CC = $previousCC
    $env:_LINK_ = $previousLink
}
