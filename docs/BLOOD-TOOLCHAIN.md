# 專案內使用 Blood 0.0.30

[桌面套件](../desktop/package.blood)及 Windows、Unix 建置腳本固定使用 Blood 0.0.30。[下載工具](../tools/fetch-blood.py)需要 Python 3.10 以上，只使用標準函式庫。它從 [Blood 官方發行頁](https://github.com/anomalyco/blood/releases/tag/v0.0.30)取得指定平台的編譯器，先核對 SHA-256，再解壓到專案內。工具不執行解出的程式，不修改系統 PATH、全域安裝或既有版本。

## 從原始碼根目錄開始

預設使用本機平台，在專案根目錄建立 `.tools/0.0.30`。請使用一般使用者權限和可信任的本機工作目錄。若目錄已存在，沿用經確認的編譯器，或加 `--output` 指向新的空缺路徑。工具會拒絕覆寫現有檔案及目錄。

Windows 與 Unix 建置腳本優先採用你指定的 `BLOOD_EXE`，其次自動選擇上述專案內工具鏈，最後才尋找系統版本。直接執行 `blood` 命令時可照下列範例指定路徑。

### Windows x64

在 PowerShell 執行。若已透過 Windows Python 啟動器安裝 Python，可換用 `py -3`。

```powershell
python -B tools/fetch-blood.py
$env:BLOOD_EXE = (Resolve-Path -LiteralPath .tools/0.0.30/bin/blood.exe).Path
$env:BLOOD_TOOLCHAIN = 'local'
& $env:BLOOD_EXE --version
```

### Apple Silicon macOS 與 Linux

```sh
python3 -B tools/fetch-blood.py
export BLOOD_EXE="$PWD/.tools/0.0.30/blood"
export BLOOD_TOOLCHAIN=local
"$BLOOD_EXE" --version
```

確認版本以 `blood 0.0.30` 開頭，再依[建置指南](../CONTRIBUTING.md)準備 Rust、Clang 和平台工具。Windows 使用 `pwsh -File tools/build.ps1`，macOS 或 Linux 使用 `sh tools/build.sh`。上述環境變數只影響目前終端機及子程序。若開新終端機，請重新設定變數即可。

Windows ZIP 的標準庫位於 `share/blood/std-store`，Unix TAR 則將 `std-store` 放在 `blood` 旁邊。請保留整個目錄。上游將 Windows 工具鏈列為實驗性。提供 Linux arm64 編譯器不代表本專案完成了該平台的整套桌面驗證。

## 離線核對和解壓

從官方發行頁取得原始壓縮檔，再提供 `--archive`，此時下載工具全程不連網。`--verify-only` 僅核對壓縮檔的 SHA-256，不建立輸出目錄，也不檢查已解壓的工具鏈。若省略 `--archive`，即使只驗證也會下載。

以下 Windows 範例假設官方 ZIP 已存入 `target`。

```powershell
python -B tools/fetch-blood.py --archive target/blood-0.0.30-windows-x86_64.zip --verify-only
python -B tools/fetch-blood.py --archive target/blood-0.0.30-windows-x86_64.zip --output target/blood-test
```

以下範例可在其他平台代為驗證 macOS 壓縮檔。正式使用時請在對應的建置主機解壓，讓檔案系統保留所需的執行權限。

```sh
python3 -B tools/fetch-blood.py --platform macos-arm64 --archive target/blood-0.0.30-macos-arm64.tar.gz --verify-only
```

若希望固定從另一個位置建置，可將 `--output` 改成自訂目錄，再將 `BLOOD_EXE` 設為該目錄中的實際編譯器。工具不會快取下載的封存檔。離線建置 Rust 或 Blood 套件仍需事先備妥各自的依賴。

## 固定版本與檔案核對

下表為[官方 0.0.30 發行資訊](https://github.com/anomalyco/blood/releases/tag/v0.0.30)列出的原始壓縮檔 SHA-256，與腳本內固定值一致。版本對應上游提交 `c28f09053cb2fdabfd3bd6ee6aa8222ad3614309`。

| `--platform` | 原始檔名 | SHA-256 |
|---|---|---|
| `windows-x86_64` | `blood-0.0.30-windows-x86_64.zip` | `cd2afe5aeeb4a63d72cf7800b27bb349a99b069ddbae7592852778dbf9fddbec` |
| `linux-x86_64` | `blood-0.0.30-linux-x86_64.tar.gz` | `634709a5df3dcea0b6922ad6d48c426cfe92987f1457c4a13e678ab4915cf1ab` |
| `linux-arm64` | `blood-0.0.30-linux-arm64.tar.gz` | `db755c912a1de54152ba1cb7bebcc0cf7266356416df4f29e650df3bae96a387` |
| `macos-arm64` | `blood-0.0.30-macos-arm64.tar.gz` | `302e8fa1c7cdf15822870f8c4577eb7fd1f4796f06beedba6f545f2ac55007ed` |

工具只允許 HTTPS 下載及重新導向。下載上限為 256 MiB，解壓內容上限為 512 MiB、4,096 個項目。工具在輸出目錄旁建立私有暫存目錄，只寫入一般檔案和資料夾，拒絕絕對路徑、父目錄跳轉、符號連結及硬連結。確認編譯器和 `sysroot.k2` 都存在且非空後，才將完整目錄移到指定位置。

雜湊不符時先確認平台、版本與下載是否完整，勿直接把錯誤訊息中的值填回腳本。版本升級時應一起核對發行頁、平台清單、套件與鎖檔、建置腳本和各平台測試結果。
