param([switch]$SkipTests)
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    if (-not $SkipTests) {
        cargo test --locked
        if ($LASTEXITCODE -ne 0) { throw 'Git plugin tests failed' }
    }
    cargo build --locked --release --target wasm32-unknown-unknown --lib
    if ($LASTEXITCODE -ne 0) { throw 'Git guest build failed' }
    cargo build --locked --release --target x86_64-pc-windows-msvc --config 'target.x86_64-pc-windows-msvc.rustflags=["-C","target-feature=+crt-static"]' --bin nanobug-git-helper
    if ($LASTEXITCODE -ne 0) { throw 'Git helper build failed' }
    cargo run --locked --example package
    if ($LASTEXITCODE -ne 0) { throw 'Git package build failed' }
} finally { Pop-Location }
