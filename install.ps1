# battery-monitor をインストールし、Windows のサインイン時にトレイで自動起動するよう登録する
#   インストール:   .\install.ps1
#   アンインストール: .\install.ps1 -Uninstall
param([switch]$Uninstall)

$dest    = Join-Path $env:LOCALAPPDATA "Programs\BatteryMonitor"
$exe     = Join-Path $dest "battery-monitor.exe"
$runKey  = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$runName = "BatteryMonitorRs"   # アプリの「自動起動」チェックボックスと同じ名前

# 起動中なら止める (exe を置き換え・削除できるように)
Get-Process battery-monitor -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500

if ($Uninstall) {
    Remove-ItemProperty -Path $runKey -Name $runName -ErrorAction SilentlyContinue
    Remove-Item $dest -Recurse -Force -ErrorAction SilentlyContinue
    Write-Host "アンインストールしました (設定ファイル %APPDATA%\BatteryMonitor は残しています)"
    return
}

$src = Join-Path $PSScriptRoot "dist\battery-monitor.exe"
if (-not (Test-Path $src)) {
    Write-Host "見つかりません: $src  (先に build.ps1 を実行してください)" -ForegroundColor Red
    exit 1
}

New-Item -ItemType Directory -Force $dest | Out-Null
Copy-Item $src $exe -Force
Set-ItemProperty -Path $runKey -Name $runName -Value "`"$exe`" --tray"

# 今すぐトレイで起動
Start-Process $exe -ArgumentList "--tray"
Start-Sleep -Seconds 2

Write-Host "インストール先: $exe"
Write-Host ("自動起動の登録: " + (Get-ItemProperty -Path $runKey -Name $runName).$runName)
$p = Get-Process battery-monitor -ErrorAction SilentlyContinue
if ($p) { Write-Host "起動中 (PID $($p.Id)) - タスクバーの通知領域を確認してください" -ForegroundColor Green }
else    { Write-Host "起動を確認できませんでした" -ForegroundColor Yellow }
