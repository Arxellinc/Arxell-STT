# Package the compiled Windows release binary into an unsigned MSIX archive
# ready for Microsoft Store submission (where Microsoft signs it automatically).
param(
    [Parameter(Mandatory = $true)][string]$IdentityName,
    [Parameter(Mandatory = $true)][string]$Publisher,
    [Parameter(Mandatory = $true)][string]$PublisherDisplayName,
    [string]$BinaryPath = '',
    [string]$OutputPath = ''
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$root = Split-Path $PSScriptRoot -Parent
$tauriConf = Get-Content -Raw (Join-Path $root 'src-tauri\tauri.conf.json') | ConvertFrom-Json
$rawVersion = [string]$tauriConf.version
if ($rawVersion -notmatch '^(\d+)\.(\d+)\.(\d+)') {
    throw "Unsupported version format in src-tauri/tauri.conf.json: $rawVersion"
}
$msixVersion = "$($Matches[1]).$($Matches[2]).$($Matches[3]).0"

if (-not $BinaryPath) {
    $candidates = @(
        (Join-Path $root '.local\target\release\arxell-speak.exe'),
        (Join-Path $root 'target\release\arxell-speak.exe')
    )
    $BinaryPath = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
}
if (-not $BinaryPath -or -not (Test-Path $BinaryPath)) {
    throw 'Compiled arxell-speak.exe not found. Build the release binary first or pass -BinaryPath.'
}
$BinaryPath = (Resolve-Path $BinaryPath).Path

if (-not $OutputPath) {
    $outDir = Join-Path (Split-Path $BinaryPath -Parent) 'bundle\msix'
    $OutputPath = Join-Path $outDir "Arxell-Speak_${rawVersion}_x64.msix"
}
$OutputPath = [IO.Path]::GetFullPath($OutputPath)
New-Item -ItemType Directory -Force (Split-Path $OutputPath -Parent) | Out-Null

$kitsRoot = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
$makeAppx = Get-ChildItem (Join-Path $kitsRoot '*\x64\makeappx.exe') -ErrorAction SilentlyContinue |
    Sort-Object { [version](Split-Path (Split-Path $_.DirectoryName -Parent) -Leaf) } -Descending |
    Select-Object -First 1
if (-not $makeAppx) {
    throw 'makeappx.exe not found in Windows 10/11 SDK. Install the Windows SDK App Certification / Packaging tools.'
}

$staging = Join-Path ([IO.Path]::GetTempPath()) ("arxell-msix-" + [Guid]::NewGuid().ToString('N'))
try {
    New-Item -ItemType Directory -Force (Join-Path $staging 'Assets') | Out-Null
    Copy-Item -LiteralPath $BinaryPath -Destination (Join-Path $staging 'arxell-speak.exe')

    $assets = @(
        'StoreLogo.png',
        'Square44x44Logo.png',
        'Square71x71Logo.png',
        'Square150x150Logo.png'
    )
    foreach ($asset in $assets) {
        $src = Join-Path $root "src-tauri\icons\$asset"
        if (-not (Test-Path $src)) {
            throw "Missing required Store icon asset: $src"
        }
        Copy-Item -LiteralPath $src -Destination (Join-Path $staging "Assets\$asset")
    }

    $templatePath = Join-Path $root 'packaging\msix\AppxManifest.xml.in'
    $manifest = Get-Content -Raw $templatePath
    $manifest = $manifest.Replace('{{IDENTITY_NAME}}', [Security.SecurityElement]::Escape($IdentityName))
    $manifest = $manifest.Replace('{{PUBLISHER}}', [Security.SecurityElement]::Escape($Publisher))
    $manifest = $manifest.Replace('{{PUBLISHER_DISPLAY_NAME}}', [Security.SecurityElement]::Escape($PublisherDisplayName))
    $manifest = $manifest.Replace('{{VERSION}}', $msixVersion)
    [IO.File]::WriteAllText((Join-Path $staging 'AppxManifest.xml'), $manifest, [Text.UTF8Encoding]::new($false))

    & $makeAppx.FullName pack /o /d $staging /p $OutputPath
    if ($LASTEXITCODE -ne 0) {
        throw "makeappx.exe failed with exit code $LASTEXITCODE"
    }

    $sha = (Get-FileHash -Algorithm SHA256 $OutputPath).Hash.ToLowerInvariant()
    Write-Output "MSIX PACKAGE COMPLETE: $OutputPath"
    Write-Output "VERSION: $msixVersion"
    Write-Output "SHA256: $sha"
} finally {
    Remove-Item -Recurse -Force $staging -ErrorAction SilentlyContinue
}
