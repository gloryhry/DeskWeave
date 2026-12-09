param(
    [switch]$Force,
    [switch]$SkipDownload
)
$ErrorActionPreference = 'Stop'
$previousProgressPreference = $global:ProgressPreference
$global:ProgressPreference = 'SilentlyContinue'
$projectRoot = Split-Path -Parent $PSScriptRoot
$ffmpegRoot = Join-Path $projectRoot '.tools\ffmpeg'
$binDir = Join-Path $ffmpegRoot 'bin'
$includeDir = Join-Path $ffmpegRoot 'include'
$packPath = Join-Path $ffmpegRoot 'ffmpeg-runtime.pack.gz'
$zipName = 'ffmpeg-n8.1-latest-win64-lgpl-shared-8.1.zip'
$baseUrl = 'https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/'
$requiredDlls = @(
    'avutil-60.dll',
    'swresample-6.dll',
    'swscale-9.dll',
    'avcodec-62.dll',
    'avformat-62.dll'
)

function Get-Crc32([byte[]]$Bytes) {
    $table = New-Object uint32[] 256
    for ($i = 0; $i -lt 256; $i++) {
        [uint32]$c = $i
        for ($j = 0; $j -lt 8; $j++) {
            if (($c -band 1) -ne 0) {
                $c = [uint32]3988292384 -bxor ($c -shr 1)
            } else {
                $c = $c -shr 1
            }
        }
        $table[$i] = $c
    }
    [uint32]$crc = ([uint32]4294967295)
    for ($i = 0; $i -lt $Bytes.Length; $i++) {
        $crc = $table[($crc -bxor $Bytes[$i]) -band 0xff] -bxor ($crc -shr 8)
    }
    return ([uint32]($crc -bxor ([uint32]4294967295)))
}

try {
    $allPresent = (Test-Path -LiteralPath $packPath)
    if ($allPresent) {
        foreach ($dll in $requiredDlls) {
            if (-not (Test-Path -LiteralPath (Join-Path $binDir $dll))) {
                $allPresent = $false
                break
            }
        }
    }
    if ($allPresent -and -not $Force) {
        Write-Host "FFmpeg 8.1 LGPL runtime cache is ready: $packPath"
        return
    }

    New-Item -ItemType Directory -Force -Path $ffmpegRoot, $binDir | Out-Null
    $checksumsFile = Join-Path $ffmpegRoot 'checksums.sha256'
    $zipPath = Join-Path $ffmpegRoot $zipName

    if (-not $SkipDownload) {
        Write-Host "Downloading FFmpeg 8.1 LGPL checksum manifest..."
        Invoke-WebRequest -Uri ($baseUrl + 'checksums.sha256') -OutFile $checksumsFile -UseBasicParsing
    }
    $expectedHash = $null
    foreach ($line in Get-Content -LiteralPath $checksumsFile) {
        if ($line -match '^\s*([0-9a-fA-F]{64})\s+\*?(.+?)\s*$') {
            if ($Matches[2] -eq $zipName) {
                $expectedHash = $Matches[1].ToLowerInvariant()
                break
            }
        }
    }
    if (-not $expectedHash) {
        throw "Unable to find SHA-256 entry for $zipName in checksums.sha256"
    }

    $needDownload = $true
    if ((Test-Path -LiteralPath $zipPath) -and -not $Force) {
        $existingHash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($existingHash -eq $expectedHash) {
            $needDownload = $false
        }
    }
    if ($needDownload) {
        if ($SkipDownload) { throw 'No verified local FFmpeg archive is available.' }
        Write-Host "Downloading $zipName..."
        Invoke-WebRequest -Uri ($baseUrl + $zipName) -OutFile $zipPath -UseBasicParsing
        $actualHash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actualHash -ne $expectedHash) {
            Remove-Item -LiteralPath $zipPath -Force -ErrorAction SilentlyContinue
            throw "SHA-256 mismatch for $zipName (expected $expectedHash, got $actualHash)"
        }
    }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [System.IO.Compression.ZipFile]::OpenRead($zipPath)
    try {
        foreach ($entry in $archive.Entries) {
            if ($entry.FullName.EndsWith('/')) { continue }
            $baseName = [System.IO.Path]::GetFileName($entry.FullName)
            $isDll = ($requiredDlls -contains $baseName) -and ($entry.FullName -match '/bin/[^/]+$')
            $isLicense = ($baseName -ieq 'LICENSE.txt') -and (($entry.FullName.Split('/').Count) -le 2)
            if ($isDll -or $isLicense) {
                $dest = Join-Path $binDir $baseName
                [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $dest, $true)
            } elseif ($entry.FullName -match '/include/(.+)$') {
                $rel = $Matches[1].Replace('/', '\')
                $dest = Join-Path $includeDir $rel
                New-Item -ItemType Directory -Force -Path (Split-Path -Parent $dest) | Out-Null
                [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $dest, $true)
            }
        }
    } finally {
        $archive.Dispose()
    }

    foreach ($dll in $requiredDlls) {
        if (-not (Test-Path -LiteralPath (Join-Path $binDir $dll))) {
            throw "Missing required FFmpeg DLL after extraction: $dll"
        }
    }

    $packFiles = @($requiredDlls)
    if (Test-Path -LiteralPath (Join-Path $binDir 'LICENSE.txt')) {
        $packFiles += 'LICENSE.txt'
    }

    $pendingPack = "$packPath.pending"
    $outStream = [System.IO.File]::Create($pendingPack)
    try {
        $gz = New-Object System.IO.Compression.GZipStream($outStream, [System.IO.Compression.CompressionLevel]::Optimal)
        try {
            $bw = New-Object System.IO.BinaryWriter($gz)
            $bw.Write([System.Text.Encoding]::ASCII.GetBytes('DWFFPK01'))
            $bw.Write([uint32]$packFiles.Count)
            foreach ($fileName in $packFiles) {
                $bytes = [System.IO.File]::ReadAllBytes((Join-Path $binDir $fileName))
                $nameBytes = [System.Text.Encoding]::UTF8.GetBytes($fileName)
                $crc = Get-Crc32 -Bytes $bytes
                $bw.Write([uint32]$nameBytes.Length)
                $bw.Write($nameBytes)
                $bw.Write([uint32]$crc)
                $bw.Write([uint64]$bytes.Length)
                $bw.Write($bytes)
            }
            $bw.Flush()
        } finally {
            $gz.Dispose()
        }
    } finally {
        $outStream.Dispose()
    }
    Move-Item -LiteralPath $pendingPack -Destination $packPath -Force
    $packSizeMb = [Math]::Round((Get-Item -LiteralPath $packPath).Length / 1MB, 2)
    Write-Host "Packed FFmpeg 8.1 LGPL runtime ($packSizeMb MB): $packPath"
} finally {
    $global:ProgressPreference = $previousProgressPreference
}
