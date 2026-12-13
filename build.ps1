# battery-monitor をリリースビルドし、dist\battery-monitor.exe にコピーする
# 必要なもの: rustup (stable-x86_64-pc-windows-gnu) と WinLibs (MinGW)
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$winlibs = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" -Directory -Filter "BrechtSanders.WinLibs*" -ErrorAction SilentlyContinue | Select-Object -First 1
if ($winlibs) { $env:PATH = "$($winlibs.FullName)\mingw64\bin;$env:PATH" }

# パスが長い場所に置くとビルドスクリプトが起動できないため、出力先は短いパスにする
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = "$env:USERPROFILE\.cargo-target\battery-monitor" }

Push-Location $PSScriptRoot
try {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { Write-Host "ビルドに失敗しました" -ForegroundColor Red; exit 1 }
    New-Item -ItemType Directory -Force dist | Out-Null
    Copy-Item "$env:CARGO_TARGET_DIR\release\battery-monitor.exe" dist\ -Force
    Write-Host "OK: $PSScriptRoot\dist\battery-monitor.exe"
} finally {
    Pop-Location
}
