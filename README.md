# battery-monitor

Windows ノート PC のバッテリーの健全性と充電状態を表示する、Rust 製のトレイ常駐 GUI アプリです。
`powercfg /batteryreport` で分かる情報を、いつでも見られるようにします。

## 機能

- **現在の充電**: 充電率、充電中 / バッテリー駆動の状態、残り時間（満充電までの時間）、残量 (mWh)、充放電レート (W)
- **バッテリーの健全性**: 設計容量に対する現在の最大容量 (%)、劣化量、充放電サイクル数
- **基本情報**: 名前、製造元、シリアル番号、化学組成、製造日、電圧、温度など（バッテリーが報告するもののみ）
- **トレイアイコン**: 色付きの数字で表示します。表示内容は「最大容量 (健全性 %)」(既定) と「充電残量 (%)」を切り替えられます。マウスを乗せると両方の値をツールチップで表示します
- **更新間隔**: 1 / 3 / 5 / 10 / 15 / 30 / 60 分から選択。AC アダプタの抜き差しは間隔を待たずに反映します
- **残量低下の通知**: 充電率が指定値 (既定 20%) を下回ると Windows の通知を出します
- **自動起動**: Windows のサインイン時にウィンドウを出さずトレイで起動できます
- ×ボタンではトレイに格納されます。終了はトレイアイコンの右クリックメニューから
- 多重起動はせず、2 回目の起動では既存のウィンドウを前面に出します

設定は `%APPDATA%\BatteryMonitor\settings.json` に保存されます。

## 動作環境

- Windows 10 / 11 (x64)
- 管理者権限は不要です

## セキュリティ上の注意

- **ダウンロードフォルダなど、他のファイルが混在するフォルダから実行しないでください。**
  exe と同じフォルダに同名の DLL (`uxtheme.dll`, `dwmapi.dll`, `userenv.dll` など) があると、
  Windows の DLL 検索順によりそちらが読み込まれます (DLL planting)。
  専用のフォルダ (`install.ps1` の既定は `%LOCALAPPDATA%\Programs\BatteryMonitor\`) に置いて実行してください。
  - exe の静的インポートは、現在の GNU ツールチェーンのビルドではコード側で防げません
    (MSVC ビルドの `/DEPENDENTLOADFLAG` で対策予定)。実行時の DLL 検索からはカレントディレクトリを外しています。
- 配布している exe にはコード署名がありません。Release に記載の SHA-256 と照合してください。

## ビルド

Rust の GNU ツールチェーンと、MinGW (WinLibs) を使ってビルドしています。

```powershell
winget install Rustlang.Rustup
rustup toolchain install stable-x86_64-pc-windows-gnu
rustup default stable-x86_64-pc-windows-gnu
winget install BrechtSanders.WinLibs.POSIX.UCRT   # 依存クレートの raw-dylib に dlltool / as が必要
```

```powershell
.\build.ps1
```

`dist\battery-monitor.exe` ができます。
ビルド出力は `%USERPROFILE%\.cargo-target\battery-monitor` に置きます（深いフォルダに置くとパス長制限でビルドスクリプトが起動できないため）。
MSVC ツールチェーンでも `cargo build --release` でビルドできるはずですが、未確認です。

## インストールと自動起動

```powershell
.\install.ps1
```

- `%LOCALAPPDATA%\Programs\BatteryMonitor\` に exe をコピーします
- `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` に `--tray` 付きで登録します（サインイン時にトレイだけで起動）
- その場でトレイで起動します

自動起動はアプリの設定画面のチェックボックスでも切り替えられます。

アンインストール:

```powershell
.\install.ps1 -Uninstall
```

## 仕組み

| ファイル | 内容 |
| --- | --- |
| `src/battery.rs` | SetupAPI でバッテリーデバイスを列挙し、`IOCTL_BATTERY_QUERY_INFORMATION` / `IOCTL_BATTERY_QUERY_STATUS` で設計容量・満充電容量・サイクル数などを取得。充電率は `GetSystemPowerStatus` (タスクバー表示と同じ値) を優先 |
| `src/tray.rs` | 専用スレッドに隠しウィンドウとメッセージループを持ち、`Shell_NotifyIconW` でトレイアイコンを管理。`SetTimer` による定期更新、`WM_POWERBROADCAST`、右クリックメニュー、通知を処理。GUI を閉じていても更新が続く |
| `src/icon.rs` | Segoe UI Bold を `ab_glyph` でラスタライズしてアイコンを描画し、HICON を生成 |
| `src/app.rs` | egui (eframe) のメインウィンドウ。日本語表示には Windows の游ゴシック / メイリオを使用 |
| `src/settings.rs` | 設定ファイルと自動起動 (レジストリ) |
