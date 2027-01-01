# 參與開發與建置

先選擇要動的層次。修改訂閱解析或分流時，只需要從共享 Rust 引擎開始。改桌面介面時再建置 Blood。模組關係見[架構說明](docs/ARCHITECTURE.md)。提交前可依[原始碼檢查](docs/REPO-CHECK.md)核對必要項目。

下列指令以完整原始碼根目錄為起點。請保留 `Cargo.lock` 與 `desktop/package.lock`。首次建置或使用下載工具會存取套件或發行檔來源。若環境必須離線，先備妥相符的鎖檔、工具和快取，Cargo 可加 `--offline`。

## 1. 最小驗證

需要 Rust 1.93 以上、Cargo 及本機連結工具。版本要求見 [workspace](Cargo.toml) 和 [mimo-engine](engine/Cargo.toml)。以下第一條只測共享引擎，第二條包含桌面 Rust 函式庫。預設略過需要另備核心、測試服務或特定環境的案例。

```sh
cargo test --locked --release -p mimo-engine --lib
cargo test --locked --release --workspace --lib
```

請看最後的 `passed`、`failed` 和 `ignored`。沒有執行的項目請在回報中單列。只需命令列介面時，另可執行 `cargo build --locked --release --bin mimo-lite`，從 `target/release` 執行 `mimo-lite --help`。一般轉發仍需另備適用的核心。

## 2. 桌面建置

桌面 UI 使用 [Dracula 0.6.0](desktop/pkg/dracula/package.blood)。原始碼已隨專案提供，可直接用現有腳本建置。請保留 [workspace.blood](desktop/workspace.blood)、`desktop/package.lock`、`desktop/dracula.lock` 與 `desktop/pkg/dracula/`。共用元件回到 Dracula 修改後再同步。操作方式、縮減行數和 M1 Pro 實測見[接入紀錄](lab/dracula.md)。

[桌面工作區](desktop/workspace.blood)與兩份建置腳本要求 Blood **0.0.30**。[本機工具鏈安裝指南](docs/BLOOD-TOOLCHAIN.md)包含四個發行檔的雜湊和離線驗證方式。先確認 `blood --version`、`rustc --version` 與 `cargo --version`。可用 `BLOOD_EXE` 指定 Blood 執行檔。已安裝 Rust 1.93.0 且未設 `RUSTUP_TOOLCHAIN` 時，腳本會優先選用它。

| 平台 | 額外工具 |
|---|---|
| Windows x64 | PowerShell 7、Visual Studio C++ Build Tools、Windows SDK 和 LLVM Clang。使用 MSVC x64 目標 |
| macOS | Xcode Command Line Tools。原生建置使用目前 Cargo host，預設 `MACOSX_DEPLOYMENT_TARGET=15.0`。目前僅有 Apple Silicon 實測紀錄 |
| Linux | Clang、OpenSSL 開發套件和 Blood 原生圖形環境，包括 wgpu-native、Vulkan、Wayland 或 XCB、xkbcommon、HarfBuzz、FreeType、Fontconfig 及繁中字型 |

**Windows**

```powershell
pwsh -File tools/build.ps1
.\dist\mimo-lite.exe --help
```

**macOS 與 Linux**

```sh
sh tools/build.sh
./dist/mimo-lite --help
```

[Windows 腳本](tools/build.ps1)與 [Unix 腳本](tools/build.sh)將 Rust 靜態庫放入 `desktop/lib` 供 Blood 連結，輸出 `dist/MimoTrip` 和 `dist/mimo-lite`，macOS 另有同層的 `MimoTrip-ui`。Mac 版需要 Python 3、Git 和 Xcode 命令列工具，詳見 [Metal 建置和驗證](tools/mac-render/README.md)與[選單列測試](lab/mac-tray.md)。Windows 輸出 `MimoTrip.exe`、`MimoTrip-ui.exe` 和 `mimo-lite.exe`。前兩個檔案必須來自同次建置並放在一起。完成後可在 `desktop` 目錄執行 `blood test --engine native` 檢查[互動測試](desktop/interaction_tests.blood)。這一步需要可用的原生介面環境。

Windows 預設建置另需 Python 3.10 以上。[準備腳本](tools/win-render/prepare.py)以 `desktop/package.lock` 指定的 Blood 0.0.30 提交建立獨立工作目錄，僅修改該副本。依序檢查 `.tools/official.git` 和 Blood 套件快取是否含有指定提交。兩者都沒有時才會透過 Git 取得上游對應標籤，並以固定提交匯出。加上 `-StockRenderer` 可只使用官方套件與 D3D12。更新 Blood 時請重新審查 Win32 主機和著色器的差異。

Windows x64 建置後可用 64 位元 Python 與 pywin32 執行以下測試。每輪使用獨立的測試桌面和空白資料夾。後兩項需要 `dist/cores/xray.exe` 及空閒的 `127.0.0.1:10818`，只用回環連線。量測方式與限制見[系統匣實測](lab/blood-memory.md)。

~~~powershell
python -I -B tools/tray-memory.py --quick --crash
python -I -B tools/tray-memory.py --with-core --crash --trials 3
python -I -B tools/tray-memory.py --lifecycle --with-core
~~~

完整的四核心和繪製測試指令見[測試報告](lab/foreground-memory.md)。逐像素測試另需 Pillow 及 NumPy。

若已有可信任的 Xray 發行檔，可指定 `pwsh -File tools/build.ps1 -CorePath C:\Xray\xray.exe` 或 `sh tools/build.sh /absolute/path/to/xray`，請換成實際路徑。來源執行檔旁須有 `LICENSE`，Unix 檔案須可執行。腳本會一起複製到 `dist/cores`。如目標已有不同內容，先核對版本，避免覆寫需要保留的檔案。

### 安裝其他核心與資料

只為需要的功能準備對應元件。一般代理可從桌面程式旁的 `cores` 或同層目錄選取核心。若設定了環境變數，需指向可信的**絕對路徑**，失效的指定路徑不會改選另一份同名檔。更多尋找順序見[核心探索](src/engine_runtime.rs)及 [Xray 探索](src/runtime.rs)。

| 用途 | 預期檔名，Windows 加 `.exe` | 環境變數 |
|---|---|---|
| Xray-core | `xray` | `MIMOTRIP_XRAY` |
| sing-box | `sing-box` | `MIMOTRIP_SING_BOX` |
| mihomo | `mihomo` | `MIMOTRIP_MIHOMO` |
| Rust Lite | `xray-rust` | `MIMOTRIP_XRAY_RUST` |

以下為 Windows x64 範例，Python 3.12 以上。macOS 和 Linux 可改用 `python3`，並將第一條的目標換為 `darwin-arm64` 或 `linux-amd64`。每條指令均可獨立執行，會下載對應元件。

```powershell
python tools/fetch-desktop-engines.py windows-amd64 dist/cores
python tools/fetch-geo.py dist/cores/geo
python tools/rust-lite.py cli --output dist/cores
```

- [核心下載工具](tools/fetch-desktop-engines.py)核對指定發行檔與授權文字的雜湊，涵蓋 sing-box 1.14.12 和 mihomo 1.19.36。桌面 TUN 另有啟動時的執行檔核對。
- [Geo 建置工具](tools/fetch-geo.py)取得 `geoip.dat`、`geosite.dat`、來源、授權與檢查碼。可用 `MIMOTRIP_GEO_DIR` 指定本機資料目錄。
- [Rust Lite 建置工具](tools/rust-lite.py)另需 Rust 1.96.0 與原生編譯工具，包含 MimoTrip 所需的標準輸入支援。不要假設一般 xray-rust CLI 接受相同的啟動參數。
- 若需要即時 HTTPS，依[偵錯器建置說明](lab/inspect/README.md)準備 `dist/tools/mimo-inspect` 與通知文字。開發時可在工具目錄放置對應的 Python 腳本，並以 `MIMOTRIP_INSPECT_PYTHON` 指定隔離環境的 Python 絕對路徑。
- macOS 封裝另需 `dist/cores/xray`、`dist/cores/LICENSE`、`dist/THIRD-PARTY-NOTICES.txt`。先放妥其他需要的核心、Geo 與工具，再執行 `sh tools/bundle-mac.sh`。若加入偵錯器，需同時提供 `dist/tools/mimo-inspect-NOTICES.txt`。輸出目錄需尚未存在。腳本做本機簽署與驗證，未執行公證。
