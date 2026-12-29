# MimoTrip 接入 Dracula

這次保留 MimoTrip 的 Rust 核心、系統匣和平台渲染器。Blood 端將視窗輪詢、原生文字讀取、分頁、常用圖表及互動測試移交 Dracula。原本的視窗結構、品牌樣式和控制項 ID 沿用。

## 改掉了哪些重複程式

| App 來源 | 原版行數 | 接入後 | 變化 | 主要改動 |
| --- | ---: | ---: | ---: | --- |
| [view.blood](../desktop/view.blood) | 386 | 356 | −30 | 流量折線、進度條及自訂卡片操作 |
| [monitor.blood](../desktop/monitor.blood) | 211 | 190 | −21 | 雙向柱狀圖、請求時間與目的地主機進度條 |
| [main.blood](../desktop/main.blood) | 460 | 441 | −19 | 畫面提交與輪詢、UTF-8 邊界檢查、分頁 |
| [debugger.blood](../desktop/debugger.blood) | 101 | 99 | −2 | 共用輸入框樣式與請求時間進度條 |
| [pages.blood](../desktop/pages.blood) | 322 | 325 | +3 | 抽出輸入框樣式，按鈕與鍵盤採用同一組頁界 |
| icons、landscape、map | 512 | 512 | 0 | 保留 app 專用繪圖 |
| **合計** | **1,992** | **1,923** | **−69** | **減少 3.46%** |

統計兩份程式快照的 `desktop/*.blood`，只計第一層的 8 個應用程式來源，排除 `package.blood`、`workspace.blood`、測試、Rust 和框架副本。逐檔以 Python `splitlines()` 計算。五個有修改的檔案從 1,480 行減到 1,411 行（−4.66%）。排除空白和整行註解後，八檔合計從 1,911 行減到 1,840 行（−71）。行數差是淨變化，其中包含新增的檢查和行為修正。

- 原有 19 處 `on_click`、8 處 `describe_label`、4 處 `describe_radio` 和 1 處 `describe_switch`，現在由 17 處 [activate](../desktop/pkg/dracula/kit.blood) 統一綁定。條件式動作只選訊息，卡片只綁一次。這些數字按來源呼叫點計算。
- 四處進度條共用 [progress](../desktop/pkg/dracula/charts.blood)。兩種流量圖使用唯讀取樣切片，資料長度不足時顯示空圖，不讀取超出範圍的取樣。
- 節點、規則、HAR、即時請求、目的地主機都使用 [Page.at](../desktop/pkg/dracula/page.blood)。資料縮減時退回有效頁，請求檢視只填入目前分頁的列。測試覆蓋切換頁籤、超出末頁、鍵盤換頁及右鍵建立規則。
- [Pump.turn](../desktop/pkg/dracula/pump.blood) 取代手寫 32 筆事件緩衝、顯示隱藏、場景縮減和渲染提交。MimoTrip 繼續決定 45 或 145 毫秒的等待上限，並先處理原生命令與 UI 程序退出。

### 共用成本

[互動測試](../desktop/interaction_tests.blood) 從 68 行增加到 90 行。為了可獨立建置，專案另帶入 665 行 Dracula 核心來源，連測試和套件定義共 1,081 行。只算生產程式，整個桌面 Blood 來源從 1,992 行增加到 2,588 行。與接入前的 Dracula 快照相比，框架本身從 479 行增加到 665 行。第一個 app 的收益是縮小自行維護的範圍，後續專案可共享這些修正。

## 測試結果

Blood 0.0.26，Windows x64 和 Apple M1 Pro（macOS 27.3、arm64）。兩平台先用原版通過 2 個 MimoTrip 原生測試，再用接入版通過 3 個 app 測試和 18 個 Dracula 測試。獨立 Dracula workspace 在 Windows 通過 24 項，Mac 通過 23 項，略過 1 項 Windows 系統匣測試。詳細值見測試數據。

### 固定 Rust 靜態庫的前後對照

在每個平台，前後使用同一份 Rust 靜態庫、Blood 內建渲染器和 release 設定。Mac 兩份 `libmimo.a` 及 Windows 兩份 `mimo.lib` 各自雜湊一致。測試畫面使用獨立的暫存使用者目錄。

| 項目 | 原版 | 接入後 |
| --- | ---: | ---: |
| Windows UI 執行檔 | 5,976,576 bytes | 5,960,192 bytes |
| M1 Pro 執行檔 | 5,282,629 bytes | 5,282,821 bytes |
| M1 Pro 顯示期間 footprint | 67.173 MiB | 65.611 MiB |
| M1 Pro 收起期間 footprint | 60.814 MiB | 59.236 MiB |
| M1 Pro 還原期間 footprint | 67.595 MiB | 66.064 MiB |

Mac 前後各跑 3 輪。以 rust-lite 和本機回音服務建立連線，每輪在開啟、收起及還原時各取樣約 1 秒，先對每次取樣加總 UI、guard 和核心的 physical footprint，再取各階段中位數，最後取 3 輪的中位數。六輪都在原連線上完成 7 次回音。樣本少且受快取和其他程序影響，無法從這組數字判定長期記憶體改善。

預覽頁碼 0 至 10，各自繪製兩幀，解析度 2320 × 1496。Mac 的 11 對 PNG 檔案完全相同。Windows 有 10 對畫面逐像素相同，首頁差異只在即時記憶體數字區內。沿用 [Windows 比對工具](../tools/win-render/compare.py) 原有的動態區域，其他像素全數一致。

### 分離程序與自訂渲染器

Mac 上另外測試同時開發中的分離程序版本。用測試專用監督程序配發行版 Blood UI，強制結束的目標僅限隔離的測試子程序。原生系統匣接手後可釋放 UI 程序，所以不能把這組數據與上表的差值歸因於 Dracula。

- 使用 Blood 原生渲染器時，3 輪收起後的整組程序 footprint 中位數為 15.752 MiB，還原至視窗可見的中位數為 414.8 ms。每輪維持同一條連線完成 10 次回音，通過 UI 意外退出、還原、背景停止及重啟核心、背景退出檢查。
- 後來的預設建置改用自訂 Metal 渲染器。用這版再跑 3 輪同樣的生命週期測試，全數通過。顯示、收起、還原的 footprint 中位數為 55.580、15.892、52.955 MiB。還原至視窗可見的中位數為 485.13 ms。這兩次分離程序測試的宿主版本也有變動，數值只描述各自的實測情況。
- 額外比對 11 頁的兩種 Metal 渲染模式，在工具核對的像素內沒有差異。用隔離的單一 UI 程序在 AppKit 內送出點擊，每種模式扣除 5 次暖機後各有 100 次有效樣本。從滑鼠放開至 GPU 完成選中像素的中位數分別為 9.07 和 9.98 ms。這是渲染器交叉測試，不能當作接入前後的延遲比較。
- Windows 預設建置成功。D3D12 與精簡渲染器的 11 頁對照，最大色階差 3，沒有超過 8 的像素。

數據檔的 `before` 和 `after` 是固定 Rust 靜態庫的兩組數據，`current` 與 `metal` 分別代表分離程序版的原生與自訂渲染器。測試未使用真實節點，未更改系統代理或 TUN。Mac 連結時，原版和接入版均警告部分 Rust 物件以 macOS 27.0 建置，高於設定的最低版本 15.0。此輪只驗證 macOS 27.3。

## 更新及重測

一般建置不需要 Dracula 開發目錄。共用修改在 Dracula 的 `pkg/dracula/` 完成並測試後，從 Dracula 根目錄以 PowerShell 7 執行下列命令。

```powershell
./dracula.ps1 sync ../desktop/mimotrip/desktop
```

同步會核對 `dracula.lock`。本地修改衝突時先人工合併，再提交套件和鎖檔。從 MimoTrip 根目錄執行平台建置，Windows 使用 `pwsh -File tools/build.ps1`，Mac 使用 `sh tools/build.sh`。接著在 `desktop/` 執行下列命令。

```sh
blood check --frozen
blood test --engine native --frozen
```

需要重測 Mac 分離程序時，在已登入圖形桌面的 Apple Silicon Mac 上，先建好發行版與測試用的 `dist/cores/xray-rust`，再從 MimoTrip 根目錄執行。測試使用本機 10818 埠，若有人使用，需等埠釋放。測試專用監督程序只放在 `target/`。

```sh
RUSTFLAGS="--cfg mimo_tray_lab" CARGO_TARGET_DIR="$PWD/target/tray-lab" \
  cargo build --release --locked --target aarch64-apple-darwin --bin mimo-tray
mkdir -p target/observed
cp target/tray-lab/aarch64-apple-darwin/release/mimo-tray target/observed/MimoTrip
cp dist/MimoTrip-ui target/observed/
python3 -B tools/tray-memory-mac.py --dist target/observed --cores dist/cores \
  --engine rust-lite --seconds 1 --trials 3 --crash --lifecycle
```
