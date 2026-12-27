# Downloads a pinned tool from its own releases, checks its SHA-256 and puts it
# on PATH for later steps. To update one, change its version and hash together.
param([Parameter(Mandatory)][ValidateSet('cargo-deny', 'minisign')][string]$Name)

$ErrorActionPreference = 'Stop'
$tools = @{
    'cargo-deny' = @{
        Url = 'https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.3/cargo-deny-0.22.3-x86_64-pc-windows-msvc.tar.gz'
        Sha256 = '244ce1116e926a0c16dec32fffcaac92f6580c14768c8609c3be6861291d724c'
        Folder = 'cargo-deny-0.22.3-x86_64-pc-windows-msvc'
    }
    'minisign' = @{
        Url = 'https://github.com/jedisct1/minisign/releases/download/2.0.1/minisign-2.0.1-win64.zip'
        Sha256 = 'c96dba875b7b8ad9c0e5f1341182ee1854f03f8b0315dfd7faa39a9770297bf9'
        Folder = 'minisign-win64\x86_64'
    }
}
$tool = $tools[$Name]
$into = Join-Path $env:RUNNER_TEMP $Name
New-Item -ItemType Directory -Force $into | Out-Null
$archive = Join-Path $into ($tool.Url -split '/')[-1]
Invoke-WebRequest -Uri $tool.Url -OutFile $archive
$hash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
if ($hash -ne $tool.Sha256) { throw "$Name has the wrong SHA-256: $hash" }
# Windows' own tar reads zip too; a GNU tar earlier on PATH would not.
& "$env:SystemRoot\System32\tar.exe" -xf $archive -C $into
if ($LASTEXITCODE -ne 0) { throw "could not unpack $Name" }
Join-Path $into $tool.Folder | Add-Content -LiteralPath $env:GITHUB_PATH
