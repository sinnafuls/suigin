<#
.SYNOPSIS
Builds the portable zip, the installer, update.json and SHA256SUMS.txt.

.DESCRIPTION
Run from anywhere: powershell -File packaging\package.ps1
Needs Inno Setup 6 (-Iscc, or installed where its installer puts it).

There are two phases, and both run by default. -BuildOnly compiles the programs
and stops. -SkipBuild packages programs that are already built, runs no cargo
and runs none of them; the release workflow signs in that phase only.

Signs with Authenticode only when WINDOWS_CERTIFICATE_BASE64 (a .pfx) and
WINDOWS_CERTIFICATE_PASSWORD are set.
#>
[CmdletBinding()]
param(
    [string]$BinDir,
    [string]$AssetDir,
    [string]$OutDir,
    [string]$Iscc,
    [switch]$BuildOnly,
    [switch]$SkipBuild,
    [switch]$TestInstaller
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
if (-not $AssetDir) { $AssetDir = Join-Path $root 'crates\ram-app\assets' }
if (-not $OutDir) { $OutDir = Join-Path $root 'target\package' }
# .NET resolves relative paths against another folder than PowerShell does.
function Get-FullPath([string]$Path) { $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path) }
$AssetDir = Get-FullPath $AssetDir
$OutDir = Get-FullPath $OutDir
if ($BinDir) { $BinDir = Get-FullPath $BinDir }

function Invoke-Checked([string]$What, [scriptblock]$Command) {
    & $Command
    if ($LASTEXITCODE -ne 0) { throw "$What failed with exit code $LASTEXITCODE" }
}

if ($BuildOnly -and $SkipBuild) { throw '-BuildOnly and -SkipBuild leave nothing to do.' }

if (-not $SkipBuild) {
    Push-Location $root
    try {
        # A clean Windows may lack the Visual C++ runtime, so it is linked in.
        $env:RUSTFLAGS = "$env:RUSTFLAGS -C target-feature=+crt-static".Trim()
        Invoke-Checked 'cargo build' { cargo build --release --locked --workspace }
        if ($BuildOnly) { return }
        if (-not $BinDir) {
            $metadata = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
            if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
            $BinDir = Join-Path $metadata.target_directory 'release'
        }
    }
    finally { Pop-Location }
}
if (-not $BinDir) {
    $target = if ($env:CARGO_TARGET_DIR) { Get-FullPath $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
    $BinDir = Join-Path $target 'release'
}

# Read from the manifest itself, so that packaging needs no cargo.
$manifestText = Get-Content -LiteralPath (Join-Path $root 'Cargo.toml') -Raw
if ($manifestText -notmatch '(?ms)^\[workspace\.package\]\s*$.*?^version\s*=\s*"([^"]+)"') {
    throw 'Cargo.toml has no workspace version.'
}
$version = $Matches[1]

$list = Import-PowerShellDataFile (Join-Path $PSScriptRoot 'files.psd1')
function Resolve-Listed([string]$Source) {
    $path = $Source.Replace('{bin}', $BinDir).Replace('{assets}', $AssetDir)
    if (-not [IO.Path]::IsPathRooted($path)) { $path = Join-Path $root $path }
    return $path
}

# Every missing file is named at once, before anything is written.
$icon = Resolve-Listed $list.Icon
$required = @($list.Files | ForEach-Object { Resolve-Listed $_.Source }) + $icon
$missing = @($required | Where-Object { -not (Test-Path -LiteralPath $_ -PathType Leaf) })
if ($missing) { throw "Listed files are missing:`n  $($missing -join "`n  ")" }

if (-not $Iscc) {
    $Iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" |
        Where-Object { Test-Path $_ } | Select-Object -First 1
}
if (-not $Iscc -or -not (Test-Path $Iscc)) { throw 'Inno Setup 6 (ISCC.exe) was not found. Pass -Iscc.' }

$stage = Join-Path $OutDir 'stage'
if (Test-Path $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
New-Item -ItemType Directory -Force $stage | Out-Null
foreach ($file in $list.Files) {
    $target = Join-Path $stage $file.Name
    New-Item -ItemType Directory -Force (Split-Path $target -Parent) | Out-Null
    Copy-Item -LiteralPath (Resolve-Listed $file.Source) -Destination $target
}

$certificate = $null
$signtool = $null
if ($env:WINDOWS_CERTIFICATE_BASE64 -or $env:WINDOWS_CERTIFICATE_PASSWORD) {
    if (-not ($env:WINDOWS_CERTIFICATE_BASE64 -and $env:WINDOWS_CERTIFICATE_PASSWORD)) {
        throw 'Set both WINDOWS_CERTIFICATE_BASE64 and WINDOWS_CERTIFICATE_PASSWORD, or neither.'
    }
    $signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" |
        Sort-Object FullName | Select-Object -Last 1 -ExpandProperty FullName
    if (-not $signtool) { throw 'signtool.exe was not found.' }
}
$timestamp = 'http://timestamp.digicert.com'

try {
    if ($signtool) {
        # Into the user's store, so the password is never on a command line.
        # Outside $OutDir, whose files are released. A delete that fails fails
        # the build.
        $pfx = Join-Path ([IO.Path]::GetTempPath()) "$([IO.Path]::GetRandomFileName()).pfx"
        try {
            [IO.File]::WriteAllBytes($pfx, [Convert]::FromBase64String($env:WINDOWS_CERTIFICATE_BASE64))
            $password = ConvertTo-SecureString $env:WINDOWS_CERTIFICATE_PASSWORD -AsPlainText -Force
            $certificate = Import-PfxCertificate -FilePath $pfx -CertStoreLocation Cert:\CurrentUser\My -Password $password
        }
        finally { if (Test-Path -LiteralPath $pfx) { Remove-Item -LiteralPath $pfx -Force } }
        foreach ($exe in Get-ChildItem $stage -Recurse -Filter *.exe) {
            Invoke-Checked "signing $($exe.Name)" {
                & $signtool sign /sha1 $certificate.Thumbprint /fd SHA256 /tr $timestamp /td SHA256 $exe.FullName
            }
        }
    }

    # Entry by entry, so that names use forward slashes on every PowerShell.
    Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
    $zipName = "suigin-$version-x64-portable.zip"
    $zipPath = Join-Path $OutDir $zipName
    if (Test-Path $zipPath) { Remove-Item -LiteralPath $zipPath -Force }
    $zip = [IO.Compression.ZipFile]::Open($zipPath, 'Create')
    try {
        foreach ($file in $list.Files) {
            [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $zip, (Join-Path $stage $file.Name), $file.Name.Replace('\', '/'), 'Optimal') | Out-Null
        }
    }
    finally { $zip.Dispose() }

    $fileList = Join-Path $OutDir 'files.iss'
    $list.Files | ForEach-Object {
        $folder = Split-Path $_.Name -Parent
        $destination = if ($folder) { "{app}\$folder" } else { '{app}' }
        'Source: "{0}"; DestDir: "{1}"; Flags: ignoreversion' -f (Join-Path $stage $_.Name), $destination
    } | Set-Content -LiteralPath $fileList -Encoding UTF8

    $defines = @(
        "/DVersion=$version"
        "/DNumericVersion=$($version -replace '[-+].*$', '')"
        "/DApp=$($list.App)"
        "/DIcon=$icon"
        "/DStage=$stage"
        "/DFileList=$fileList"
        "/DOutDir=$OutDir"
    )
    if ($signtool) {
        # Inno's own quoting: $q is a quote, $f the file.
        $command = '$q{0}$q sign /sha1 {1} /fd SHA256 /tr {2} /td SHA256 $f' -f $signtool, $certificate.Thumbprint, $timestamp
        $defines += '/DSign', "/Ssuigin=$command"
    }
    $script = Join-Path $PSScriptRoot 'suigin.iss'
    Invoke-Checked 'ISCC' { & $Iscc /Qp @defines $script }
    if ($TestInstaller) {
        Invoke-Checked 'ISCC (test installer)' { & $Iscc /Qp /DTestInstall @defines $script }
    }
}
finally {
    if ($certificate) { Remove-Item -LiteralPath "Cert:\CurrentUser\My\$($certificate.Thumbprint)" -DeleteKey -Force }
}

# What the release workflow signs. The names must match crates\ram-update.
$released = @($zipName, "suigin-$version-x64-setup.exe" | ForEach-Object {
    $item = Get-Item -LiteralPath (Join-Path $OutDir $_)
    [ordered]@{
        name = $_
        size = $item.Length
        sha256 = (Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    }
})
$manifest = [ordered]@{ product = 'suigin'; version = $version; files = $released }
$utf8 = New-Object Text.UTF8Encoding $false
[IO.File]::WriteAllText((Join-Path $OutDir 'update.json'), ($manifest | ConvertTo-Json -Depth 4), $utf8)
$sums = ($released | ForEach-Object { "$($_.sha256)  $($_.name)" }) -join "`n"
[IO.File]::WriteAllText((Join-Path $OutDir 'SHA256SUMS.txt'), "$sums`n", $utf8)

Remove-Item -LiteralPath $stage -Recurse -Force
Remove-Item -LiteralPath $fileList -Force
Get-ChildItem $OutDir -File | ForEach-Object { '{0,12:N0}  {1}' -f $_.Length, $_.Name }
