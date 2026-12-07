$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$privateCargo = Join-Path $projectRoot '.tools\cargo'
$privateRustup = Join-Path $projectRoot '.tools\rustup'

# The optional workspace-local toolchain is used only when present.
# Normal checkouts keep the caller's installed Rust / Developer PowerShell environment.
if (Test-Path -LiteralPath (Join-Path $privateCargo 'bin\cargo.exe')) {
    $env:CARGO_HOME = $privateCargo
    $env:PATH = "$privateCargo\bin;$env:PATH"
    if (Test-Path -LiteralPath (Join-Path $privateRustup 'toolchains')) { $env:RUSTUP_HOME = $privateRustup }
}

# Portable builds use the static Visual C++ runtime. Keep existing caller flags.
if ($env:RUSTFLAGS -notmatch 'target-feature=\+crt-static') {
    $env:RUSTFLAGS = (($env:RUSTFLAGS, '-C target-feature=+crt-static') | Where-Object { $_ }) -join ' '
}

$privateIncludeRoot = Join-Path $projectRoot '.tools\sdk\c\Include'
if (Test-Path -LiteralPath $privateIncludeRoot) {
    $vsInstallations = @()
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (Test-Path -LiteralPath $vswhere) { $vsInstallations += @(& $vswhere -all -products '*' -property installationPath) }
    foreach ($programDirectory in @(${env:ProgramFiles(x86)}, $env:ProgramFiles) | Where-Object { $_ } | Select-Object -Unique) {
        $vsDirectory = Join-Path $programDirectory 'Microsoft Visual Studio'
        if (Test-Path -LiteralPath $vsDirectory) {
            $vsInstallations += @(Get-ChildItem -Path "$vsDirectory\*\*" -Directory -ErrorAction SilentlyContinue | Select-Object -ExpandProperty FullName)
        }
    }
    $vcCandidates = @()
    if ($env:VCToolsInstallDir -and (Test-Path -LiteralPath $env:VCToolsInstallDir)) { $vcCandidates += Get-Item -LiteralPath $env:VCToolsInstallDir }
    foreach ($installation in $vsInstallations | Where-Object { $_ } | Select-Object -Unique) {
        $vcDirectory = Join-Path $installation 'VC\Tools\MSVC'
        if (Test-Path -LiteralPath $vcDirectory) { $vcCandidates += Get-ChildItem -LiteralPath $vcDirectory -Directory }
    }
    $vcRoot = $null
    $compilerDirectory = $null
    foreach ($candidate in $vcCandidates | Sort-Object { [version]$_.Name.TrimEnd('\') } -Descending) {
        foreach ($hostArchitecture in @('Hostx64', 'Hostx86')) {
            $compiler = Join-Path $candidate.FullName "bin\$hostArchitecture\x64"
            if (Test-Path -LiteralPath (Join-Path $compiler 'cl.exe')) {
                $vcRoot = $candidate.FullName
                $compilerDirectory = $compiler
                break
            }
        }
        if ($vcRoot) { break }
    }

    $sdkVersion = Get-ChildItem -LiteralPath $privateIncludeRoot -Directory |
        Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'ucrt') } |
        Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
    $sdkLib = Join-Path $projectRoot '.tools\sdk-x64\c'
    $sdkBin = if ($sdkVersion) { Join-Path $projectRoot ".tools\sdk\c\bin\$($sdkVersion.Name)\x64" }
    $crtLib = $null
    foreach ($package in @('vc2022', 'vc-crt', 'vc-crt14.50')) {
        $crtRoot = Join-Path $projectRoot ".tools\$package\Contents\VC\Tools\MSVC"
        if (Test-Path -LiteralPath $crtRoot) {
            foreach ($candidate in Get-ChildItem -LiteralPath $crtRoot -Directory | Sort-Object { [version]$_.Name } -Descending) {
                $candidateLibrary = Join-Path $candidate.FullName 'lib\x64'
                if (Test-Path -LiteralPath (Join-Path $candidateLibrary 'libcmt.lib')) { $crtLib = $candidateLibrary; break }
            }
        }
        if ($crtLib) { break }
    }
    if (-not $crtLib -and $vcRoot) {
        $candidateLibrary = Join-Path $vcRoot 'lib\x64'
        if (Test-Path -LiteralPath (Join-Path $candidateLibrary 'libcmt.lib')) { $crtLib = $candidateLibrary }
    }

    if ($vcRoot -and $sdkVersion -and $crtLib -and
        (Test-Path -LiteralPath "$sdkLib\ucrt\x64\libucrt.lib") -and
        (Test-Path -LiteralPath "$sdkLib\um\x64\kernel32.lib") -and
        (Test-Path -LiteralPath "$sdkBin\rc.exe")) {
        $sdkInclude = $sdkVersion.FullName
        $libraryPaths = @($crtLib)
        $onecoreLib = Join-Path (Split-Path $crtLib -Parent) 'onecore\x64'
        if (Test-Path -LiteralPath $onecoreLib) { $libraryPaths += $onecoreLib }
        $libraryPaths += @("$sdkLib\ucrt\x64", "$sdkLib\um\x64")
        $env:LIB = $libraryPaths -join ';'
        $env:INCLUDE = "$vcRoot\include;$sdkInclude\ucrt;$sdkInclude\shared;$sdkInclude\um;$sdkInclude\winrt"
        $env:CC = Join-Path $compilerDirectory 'cl.exe'
        $env:PATH = "$sdkBin;$compilerDirectory;$env:PATH"
        $privateLinker = Join-Path $privateRustup 'toolchains\stable-x86_64-pc-windows-msvc\lib\rustlib\x86_64-pc-windows-msvc\bin\rust-lld.exe'
        if (Test-Path -LiteralPath $privateLinker) { $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = $privateLinker }
    } else {
        Write-Verbose 'Workspace SDK/compiler set is incomplete; keeping the installed Developer PowerShell environment.'
    }
}
