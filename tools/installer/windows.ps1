#requires -Version 7.0
# Build both Windows release assets. Requires Inno Setup 6.3+ or 7.
# pwsh -File tools/installer/windows.ps1 -Archive dist/MimoTrip-minimal-windows-x64.zip -Out target/release -Version 0.3.3
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Archive,
    [Parameter(Mandatory)] [string] $Out,
    [Parameter(Mandatory)] [ValidatePattern('^\d{1,5}\.\d{1,5}\.\d{1,5}$')] [string] $Version,
    [string] $Compiler = $env:ISCC
)
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'Use PowerShell 7 on Windows.' }
if ($Version.Split('.') | Where-Object { [int]$_ -gt 65535 }) { throw 'Invalid Windows version.' }

function Find-MimoCompiler {
    if ($Compiler) { return (Get-Item -LiteralPath $Compiler).FullName }
    $tool = Get-Command ISCC.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($tool) { return $tool.Source }
    foreach ($major in 7, 6) {
        foreach ($base in $env:ProgramFiles, ${env:ProgramFiles(x86)}, "$env:LOCALAPPDATA\Programs") {
            if (-not $base) { continue }
            $exe = Join-Path $base "Inno Setup $major\ISCC.exe"
            if (Test-Path -LiteralPath $exe -PathType Leaf) { return $exe }
        }
    }
    throw 'Inno Setup 6.3+ or 7 is required. Supply -Compiler with the path to ISCC.exe.'
}

function Assert-MimoX64([string] $Path) {
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw "Not a Windows executable: $Path" }
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw "Expected a Windows x64 executable: $Path"
        }
    } finally { $reader.Dispose() }
}

function Expand-MimoPayload([string] $Zip, [string] $Destination) {
    # Limit both artifacts to the packaged apps, Rust Lite and accompanying notices.
    $programs = 'MimoTrip.exe', 'MimoTrip-ui.exe', 'mimo-lite.exe', 'cores/xray-rust.exe'
    $required = $programs + @('cores/RustLite-LICENSE', 'cores/RustLite-NOTICE.txt')
    $files = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    $inputZip = [IO.Compression.ZipFile]::OpenRead($Zip)
    try {
        $total = 0L
        foreach ($entry in $inputZip.Entries) {
            $name = $entry.FullName
            if ($name -in 'cores/', 'cores/geo/', 'tools/') { continue }
            $notice = $name -match '^(?:cores/(?:geo/)?|tools/)?[A-Za-z0-9_-][A-Za-z0-9_.-]*(?:LICENSE|\.txt|\.md|\.rs)$'
            if (($name -notin $programs -and $name -ne 'cores/LICENSE' -and -not $notice) -or
                -not $files.Add($name) -or (($entry.ExternalAttributes -shr 16) -band 0xf000) -eq 0xa000) {
                throw "Unexpected or duplicate release file: $name"
            }
            $total += $entry.Length
            if ($entry.Length -le 0 -or $total -gt 256MB -or $files.Count -gt 128) {
                throw "Invalid release payload size at $name"
            }
        }
        foreach ($name in $required) {
            if (-not $files.Contains($name)) { throw "Missing required release file: $name" }
        }
        [IO.Compression.ZipFileExtensions]::ExtractToDirectory($inputZip, $Destination)
        foreach ($name in $programs) { Assert-MimoX64 (Join-Path $Destination $name) }
    } finally { $inputZip.Dispose() }
}

$iscc = Find-MimoCompiler
$source = Get-Item -LiteralPath $Archive
if ($source.PSIsContainer -or $source.Length -le 0 -or $source.Length -gt 128MB) {
    throw 'Expected a non-empty minimal Windows ZIP of at most 128 MiB.'
}
$dest = [IO.Directory]::CreateDirectory($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out))
$work = [IO.Directory]::CreateDirectory((Join-Path $dest.FullName ([IO.Path]::GetRandomFileName())))
$portable = 'MimoTrip-Windows-x64.zip'
$setup = 'MimoTrip-Setup-x64.exe'
try {
    $zip = Join-Path $work.FullName $portable
    $payload = Join-Path $work.FullName 'payload'
    [IO.File]::Copy($source.FullName, $zip)
    Expand-MimoPayload $zip $payload
    & $iscc '/Q' "/O$($work.FullName)" "/DReleaseVersion=$Version" "/DPayload=$payload" "$PSScriptRoot\windows.iss"
    if ($LASTEXITCODE -ne 0) { throw "ISCC failed with exit code $LASTEXITCODE." }
    $exe = Get-Item -LiteralPath (Join-Path $work.FullName $setup)
    # Inno pads text resources to a fixed width. Validate both the numeric and display versions.
    $info = $exe.VersionInfo
    if ($exe.Length -lt 1MB -or $exe.Length -gt 128MB -or
        $info.ProductName.Trim() -ne 'MimoTrip' -or $info.ProductVersion.Trim() -ne $Version -or
        $info.ProductVersionRaw -ne [version]"$Version.0") {
        throw 'Unexpected setup executable size or product version.'
    }
    foreach ($name in $portable, $setup) {
        $path = Join-Path $dest.FullName $name
        [IO.File]::Move((Join-Path $work.FullName $name), $path, $true)
        Get-Item -LiteralPath $path | Select-Object Name, Length
    }
} finally {
    if ($work.Parent.FullName -eq $dest.FullName -and -not ($work.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        Remove-Item -LiteralPath $work.FullName -Recurse -Force
    }
}
