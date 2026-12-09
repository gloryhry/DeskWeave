param([switch]$Debug, [switch]$NoEmbedFfmpeg)
$ErrorActionPreference = 'Stop'
$previousProgressPreference = $global:ProgressPreference
$global:ProgressPreference = 'SilentlyContinue'
$projectRoot = Split-Path -Parent $PSScriptRoot
$previousNoEmbedFfmpeg = $env:DESKWEAVE_NO_EMBED_FFMPEG
Push-Location $projectRoot
try {
    . "$PSScriptRoot\env.ps1"
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw 'Rust MSVC cargo is required. See docs/BUILD.md.' }
    if (-not (Get-Command rc.exe -ErrorAction SilentlyContinue)) { throw 'Windows SDK rc.exe is required. Open Developer PowerShell for Visual Studio; see docs/BUILD.md.' }
    if ($NoEmbedFfmpeg) {
        $env:DESKWEAVE_NO_EMBED_FFMPEG = '1'
    } else {
        Remove-Item Env:DESKWEAVE_NO_EMBED_FFMPEG -ErrorAction SilentlyContinue
        & "$PSScriptRoot\fetch_ffmpeg.ps1"
    }
    $buildArguments = @('build','--locked','-p','deskweave')
    $configuration = 'debug'
    if (-not $Debug) { $buildArguments += '--release'; $configuration = 'release' }
    & cargo @buildArguments
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    $destination = Join-Path $projectRoot 'dist\DeskWeave-win-x64'
    New-Item -ItemType Directory -Force -Path $destination | Out-Null
    Copy-Item -LiteralPath "target\$configuration\DeskWeave.exe" -Destination "$destination\DeskWeave.exe" -Force
    Copy-Item -LiteralPath README.md -Destination "$destination\README.md" -Force
    Copy-Item -LiteralPath LICENSE -Destination "$destination\LICENSE" -Force
    foreach ($folder in @('docs','ui')) {
        $targetFolder = Join-Path $destination $folder
        New-Item -ItemType Directory -Force -Path $targetFolder | Out-Null
        Copy-Item -Path "$folder\*" -Destination $targetFolder -Recurse -Force
    }
    if (Test-Path docs\VALIDATION_REPORT.md) { Copy-Item docs\VALIDATION_REPORT.md "$destination\VALIDATION_REPORT.md" -Force }
    $metadata = & cargo metadata --locked --format-version 1 --filter-platform x86_64-pc-windows-msvc --offline
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
    $packages = ($metadata | ConvertFrom-Json).packages
    $notices = @('DeskWeave third-party notices', 'Licenses below cover Rust dependencies and the optional dynamically loaded FFmpeg runtime. Full license files follow.', '')
    foreach ($package in $packages | Sort-Object name) {
        if ($package.name -like 'deskweave*') { continue }
        $notices += "=== $($package.name) $($package.version) | $($package.license) ==="
        $packageDirectory = Split-Path $package.manifest_path -Parent
        foreach ($file in Get-ChildItem -LiteralPath $packageDirectory -File | Where-Object Name -Match '^(LICENSE|COPYING|NOTICE)') {
            $notices += $file.Name
            $notices += Get-Content -LiteralPath $file.FullName -Raw
        }
        $notices += ''
    }
    $ffmpegBin = Join-Path $projectRoot '.tools\ffmpeg\bin'
    if (Test-Path -LiteralPath (Join-Path $ffmpegBin 'LICENSE.txt')) {
        $notices += @(
            '=== FFmpeg 8.1 LGPL shared runtime ===',
            'License: LGPL-3.0-or-later (see upstream LICENSE.txt below). FFmpeg is dynamically loaded, not statically linked.',
            'Build provider and corresponding build recipes: https://github.com/BtbN/FFmpeg-Builds',
            'FFmpeg source: https://ffmpeg.org/download.html and https://github.com/FFmpeg/FFmpeg/tree/release/8.1',
            'Embedded DLLs are extracted to the profile runtime/ffmpeg-8.1-lgpl directory before loading.',
            'A compatible set of replacement DLLs may be placed beside DeskWeave.exe.',
            'Runtime binaries are not included in the DeskWeave source archive; fetch_ffmpeg.ps1 retrieves them.',
            (Get-Content -LiteralPath (Join-Path $ffmpegBin 'LICENSE.txt') -Raw),
            ''
        )
        if ($NoEmbedFfmpeg) {
            foreach ($dll in @('avutil-60.dll','swresample-6.dll','swscale-9.dll','avcodec-62.dll','avformat-62.dll')) {
                Copy-Item -LiteralPath (Join-Path $ffmpegBin $dll) -Destination $destination -Force
            }
        }
    }
    $notices | Set-Content -LiteralPath "$destination\THIRD_PARTY_NOTICES.txt" -Encoding utf8
    Compress-Archive -Path "$destination\*" -DestinationPath (Join-Path $projectRoot 'dist\DeskWeave-win-x64.zip') -Force
    # Explicit allowlist: no caches, toolchains, build outputs, Git data or test profiles.
    $sourceEntries = @('Cargo.toml','Cargo.lock','README.md','LICENSE','.gitignore','apps','crates','db','docs','scripts','ui')
    if (Test-Path -LiteralPath '.github') { $sourceEntries += '.github' }
    Compress-Archive -LiteralPath $sourceEntries -DestinationPath (Join-Path $projectRoot 'dist\DeskWeave-source.zip') -Force
    $releaseFiles = @("$destination\DeskWeave.exe", (Join-Path $projectRoot 'dist\DeskWeave-win-x64.zip'), (Join-Path $projectRoot 'dist\DeskWeave-source.zip'))
    $checksums = foreach ($file in $releaseFiles) { $hash = Get-FileHash -LiteralPath $file -Algorithm SHA256; "$($hash.Hash.ToLowerInvariant())  $([System.IO.Path]::GetFileName($file))" }
    $checksums | Set-Content -LiteralPath (Join-Path $projectRoot 'dist\SHA256SUMS.txt') -Encoding ascii
    Get-FileHash -LiteralPath "$destination\DeskWeave.exe" -Algorithm SHA256 | Format-List
    Get-Item -LiteralPath $releaseFiles | Select-Object FullName,Length
} finally {
    $global:ProgressPreference = $previousProgressPreference
    if ($null -eq $previousNoEmbedFfmpeg) {
        Remove-Item Env:DESKWEAVE_NO_EMBED_FFMPEG -ErrorAction SilentlyContinue
    } else {
        $env:DESKWEAVE_NO_EMBED_FFMPEG = $previousNoEmbedFfmpeg
    }
    Pop-Location
}
