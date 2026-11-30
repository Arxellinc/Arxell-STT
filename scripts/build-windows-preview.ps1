# Build an unsigned internal preview with the current source and pinned tools.
# No drivers, system SDK, service, policy or persistent PATH changes are made.
param(
    [Parameter(Mandatory=$true)][string]$VulkanSdk,
    [Parameter(Mandatory=$true)][string]$SpirvHeaders,
    [Parameter(Mandatory=$true)][string]$TargetDirectory
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
function Invoke-Checked([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program failed with exit code $LASTEXITCODE" }
}

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (-not (Test-Path $vswhere)) { throw 'Visual Studio Build Tools are required; nothing was installed.' }
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vs) { throw 'No MSVC C++ build tools found.' }
$dev = Join-Path $vs 'Common7\Tools\VsDevCmd.bat'
$batch = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName() + '.cmd')
try {
    @('@echo off', "call `"$dev`" -no_logo -arch=x64 -host_arch=x64 >nul", 'if errorlevel 1 exit /b 1', 'set') | Set-Content -Encoding ASCII $batch
    # Capture environment in memory only. Never print or log the `set` output.
    $lines = & $env:ComSpec /d /c "`"$batch`""
    if ($LASTEXITCODE -ne 0) { throw 'Could not initialize the MSVC build environment.' }
    foreach ($line in $lines) {
        $index = $line.IndexOf('=')
        if ($index -gt 0) { [Environment]::SetEnvironmentVariable($line.Substring(0,$index), $line.Substring($index+1), 'Process') }
    }
} finally { Remove-Item $batch -ErrorAction SilentlyContinue }

$env:VULKAN_SDK = (Resolve-Path $VulkanSdk).Path
$env:PATH = "$env:VULKAN_SDK\Bin;$(Join-Path $vs 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin');$(Join-Path $vs 'Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja');$env:PATH"
foreach ($file in 'Bin\glslc.exe','Include\vulkan\vulkan.h','Lib\vulkan-1.lib') {
    if (-not (Test-Path (Join-Path $env:VULKAN_SDK $file))) { throw "Missing SDK build file: $file" }
}
if (-not (Test-Path "$env:WINDIR\System32\vulkan-1.dll")) {
    throw 'The GPU driver Vulkan runtime is missing. No drivers were installed; arrange a driver update before continuing.'
}
$headers = (Resolve-Path $SpirvHeaders).Path
if (-not (Test-Path (Join-Path $headers 'share\cmake\SPIRV-Headers\SPIRV-HeadersConfig.cmake'))) {
    throw 'SPIRV-Headers CMake package missing; use the pinned header installation described in README.'
}
$env:CMAKE_PREFIX_PATH = $headers
$env:CARGO_TARGET_DIR = [IO.Path]::GetFullPath($TargetDirectory)
# Copied CMake caches can retain absolute SDK/system-profile paths. Use a
# dedicated clean target for the first build of each source snapshot.
$env:CARGO_BUILD_JOBS = '2'
$env:CMAKE_BUILD_PARALLEL_LEVEL = '2'
New-Item -ItemType Directory -Force $env:CARGO_TARGET_DIR | Out-Null
Invoke-Checked 'glslc.exe' @('--version')
Invoke-Checked 'cmake.exe' @('--version')
Invoke-Checked 'cargo.exe' @('--version')
Invoke-Checked 'rustc.exe' @('--version')
if ((& rustc.exe -vV) -notcontains 'host: x86_64-pc-windows-msvc') {
    throw 'This helper produces x64 MSVC installers; use the x86_64-pc-windows-msvc host toolchain.'
}
Invoke-Checked 'node.exe' @('--version')
Invoke-Checked 'npm.cmd' @('ci','--ignore-scripts','--no-audit','--no-fund')
Push-Location (Join-Path $root 'src-tauri')
try { Invoke-Checked 'cargo.exe' @('test','--locked') }
finally { Pop-Location }
$bundleStarted = [DateTime]::UtcNow
Invoke-Checked (Join-Path $root 'node_modules\.bin\tauri.cmd') @('build','--ci','--no-sign','--bundles','nsis','--','--locked')

$installers = @(Get-ChildItem (Join-Path $env:CARGO_TARGET_DIR 'release\bundle\nsis') -Filter '*0.1.2-rc.6*setup.exe')
if ($installers.Count -ne 1) { throw "Expected one rc.6 NSIS installer, found $($installers.Count)." }
$installer = $installers[0]
if ($installer.LastWriteTimeUtc -lt $bundleStarted) { throw 'Installer predates this bundling attempt; refusing a stale artifact.' }
$destination = Join-Path $root 'preview-artifacts'
New-Item -ItemType Directory -Force $destination | Out-Null
$name = 'Arxell-Speak-0.1.2-rc.6-internal-preview-windows-x64-setup.exe'
Copy-Item -LiteralPath $installer.FullName -Destination (Join-Path $destination $name)
Copy-Item (Join-Path $root 'docs\INTERNAL-PREVIEW.md') (Join-Path $destination 'README-INTERNAL-PREVIEW.md')
$sha = (Get-FileHash -Algorithm SHA256 (Join-Path $destination $name)).Hash.ToLowerInvariant()
"$sha  $name" | Set-Content -Encoding ASCII (Join-Path $destination 'SHA256SUMS.txt')
$source = if (Test-Path (Join-Path $root 'SOURCE-INFO.json')) { Get-Content -Raw (Join-Path $root 'SOURCE-INFO.json') | ConvertFrom-Json } else { $null }
[ordered]@{
    version='0.1.2-rc.6'; build_id='internal-preview-windows-com-1'; internal_preview=$true; signed=$false
    source=$source; installer=$name; sha256=$sha; windows_rust_tests='passed'
    rustc=(& rustc.exe --version); vulkan_sdk=(Split-Path $env:VULKAN_SDK -Leaf)
    spirv_headers_prefix=(Split-Path $headers -Leaf)
    runtime_gpu_validation='pending'; microphone_and_desktop_validation='pending'
} | ConvertTo-Json -Depth 8 | Set-Content -Encoding UTF8 (Join-Path $destination 'BUILD-INFO.json')
Write-Output "INTERNAL PREVIEW BUILD COMPLETE: $name"
Write-Output "SHA256: $sha"
