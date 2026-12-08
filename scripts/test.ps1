param([switch]$NativeGraphics,[switch]$LiveSync)
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
Push-Location $projectRoot
try {
    . "$PSScriptRoot\env.ps1"
    & cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { throw 'Formatting check failed' }
    & cargo test --workspace --all-targets --locked
    if ($LASTEXITCODE -ne 0) { throw 'Tests failed' }
    & cargo clippy --workspace --all-targets --locked -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'Clippy failed' }
    if ($NativeGraphics) {
        & cargo test -p deskweave-render --test native_smoke --locked -- --ignored
        if ($LASTEXITCODE -ne 0) { throw 'Native graphics smoke test failed' }
    }
    if ($LiveSync) {
        & cargo run -p deskweave-core --example sync_check --locked -- target/live-sync-check
        if ($LASTEXITCODE -ne 0) { throw 'Live network check failed' }
    }
} finally { Pop-Location }
