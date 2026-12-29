# macOS Retina 渲染與量測

`sh tools/build.sh` 在暫存工作區建置 Blood 的 macOS 視窗後端。腳本核對 `desktop/package.lock` 中的提交版本，優先讀取本機的 Blood Git 存放庫或套件快取。若兩處都沒有該版本，會下載上游標籤並依鎖定的提交取出原始碼。已安裝的套件維持原樣。

## 前景記憶體

- 視窗主機只在 AppKit 主執行緒上弱引用主視窗，釋放後可重新尋找。選單完成啟動時優先重用空選單。側欄需要原生半透明材質時才建立 `NSVisualEffectView`，主視窗保留系統標題列。總覽和紀錄頁首次讀取活動時，從常駐程序一次取得最多 64 條 UTF-8 訊息，每條最多 512 位元組。換幀、執行指令或輪詢選單後失效。
- 總覽有鍵盤焦點時不會主動啟用輸入法。第一個文字編輯游標啟用時，恢復使用標準的 `NSTextInputContext`，此後保留到視窗程序結束。編輯過的視窗可能佔用更多 RSS。
- `prefetch.h` 使用短暫的子程序預載固定標籤。可用 `MIMOTRIP_LABEL_PREFETCH=0` 單獨停用。`sh tools/mac-tray-lab.sh --trials 3 --seconds 1.6 --opening --crash --lifecycle --check-rss` 分別檢查開窗期間 UI 與子程序的同步合計，以及穩定後 UI、所有相關程序的 RSS。門檻按 50,000,000 和 100,000,000 位元組判斷，超標傳回非零。請在圖形工作階段依序執行各測試，保留測試視窗焦點。
- `glyphs.h` 在 `~/Library/Caches/MimoTrip/Labels-v1.bin` 重用系統 PingFang 的單色字形。只允許固定介面標籤與特定數值格式寫入，數值中的拉丁字元不存檔。檔案含遮罩、字形邊界及快取鍵，不含字串或排版位置。系統版本、字型檔、字重、字級、縮放、字形及次像素位置必須吻合。資料上限為 512 KiB，另有 64 位元組標頭。
- 快取目錄和檔案為使用者私有，禁止追蹤符號連結。拒絕不安全的權限、損壞或超出範圍的資料，未命中時交由系統繪製。初次啟動、變更螢幕比例、清理快取或顯示新節點名稱可能增加 RSS。可在完全退出程式後移除該檔，或以 `MIMOTRIP_LABEL_CACHE=0 dist/MimoTrip` 停用。

- `metal.py` 讓字形、字碼、標籤和寬度快取依使用順序分配實體列。雜湊表只需記錄列號，保留原本的容量、探查順序、字型鎖和淘汰條件。清空時只需重設使用過的列和索引。
- Mac 視窗和選單子程序會請系統配置器使用 `MallocMaxMagazines=2`、`MallocSpaceEfficient=1`。啟動時保留使用者已設定的值。完全退出後執行 `MIMOTRIP_SYSTEM_MALLOC=1 dist/MimoTrip` 可停用這兩項提示。這些提示的效果依系統而異。核心和常駐管理程序不套用這項修改。
- 選單列的 36 × 36 圖示直接由 RGBA 建立原生圖片，保留 18 點顯示尺寸和閒置狀態的範本著色。
- AppKit 先以空白主選單完成 `finishLaunching`，接著在處理第一個事件前裝上 Blood 的原生選單和快捷鍵。這樣可以減少啟動時載入的系統元件。
- 繪圖期間保留三個 Metal drawable 的容量、原始 Retina 尺寸、CoreText 和既有著色器。最後一次繪圖後至少 320 毫秒，若三組 GPU 工作均已結束、沒有覆蓋層且畫面至少有一百萬像素，才嘗試回收備用緩衝區。透過 `nextDrawable` 取得一個未送交繪製或顯示的 1 × 1 備用資源，隨即在同一筆交易中恢復原尺寸。下一幀可能需要重新配置緩衝區。
- macOS 會決定何時回收 IOSurface。節省的空間可能僅反映於 physical footprint。若要在同一個執行檔中停用這項回收機制，請先完全退出，再執行 `MIMOTRIP_RENDERER=stock dist/MimoTrip`。如需完全沿用上游視窗後端，執行 `MIMO_STOCK_METAL=1 sh tools/build.sh` 重新編譯。

## 重現畫面與速度測試

從專案根目錄執行。使用 macOS 圖形登入工作階段、2× 螢幕、Xcode 命令列工具和 Python 3。下面的 `BLOOD_EXE` 必須指向本機編譯器的絕對路徑。

```sh
export BLOOD_EXE="${BLOOD_EXE:-$PWD/.tools/0.0.26/blood}"
export BLOOD_TOOLCHAIN=local
sh tools/build.sh
python3 -B tools/mac-render/smoke.py
python3 -B tools/mac-render/glyphs_test.py --exe dist/MimoTrip-ui --cold
out="$PWD/target/mac-render-check"
mkdir -p "$out"
(cd desktop && "$BLOOD_EXE" build --release -o "$out/Reference")
python3 -B tools/mac-render/prepare.py --compiler "$BLOOD_EXE" --probe --exe "$out/Bench"
python3 -B tools/mac-render/compare.py --reference "$out/Reference" \
  --exe dist/MimoTrip-ui --probe "$out/Bench" --host dist/MimoTrip > "$out/report.json"
```

比較新舊兩組常駐程序和測試探針時，`repeat.py` 逐輪輪替先後次序。`--reopen` 在各自的隔離目錄連續啟動兩次，可觀察已建立快取時的變化。輸出為逐行 JSON，`launch` 為 1 或 2。每輪使用全新目錄，兩組之間不共用快取。

```sh
python3 -B tools/mac-render/repeat.py --old "$old/MimoTrip" "$old/Bench" \
  --new dist/MimoTrip "$out/Bench" --rounds 3 --reopen > "$out/pairs.ndjson"
```

`smoke.py` 在暫存目錄編譯 Blood 隨附的原生 Metal 測試，包含字型並行、180 幀離屏繪製、圖集壓力和失敗復原。

**`Bench` 僅供測試。** 它會自動操作自己的視窗，請將它保留在 `target` 內。量測使用隔離的使用者目錄，不匯入節點、不啟動代理，也不擷取使用者桌面。

| 測項 | 解讀方法 |
| --- | --- |
| 畫面 | 比較上游與新版視窗後端輸出的 11 頁離屏 PNG。用 CoreGraphics 解碼為 2320 × 1496 的 sRGB RGBA。只排除首頁記憶體數字所在區域（x 1920–2159，y 832–872）。任何其他像素差異均會使檢查失敗。 |
| 離屏重繪 | 每頁預熱 5 次，再記錄 120 次已準備好的繪圖命令送入 Metal 至完成的時間，單位為微秒。包含文字處理，未計入 Blood 佈局、程序通訊和螢幕顯示。 |
| 視窗切頁 | 向測試程式自己的 AppKit 事件佇列送出滑鼠移動、按下及放開事件，各相隔約 35 毫秒。切換總覽、節點、訂閱、流量和地圖。預熱 5 次後量測 100 次，每 25 次安排一次 640 毫秒的停頓。從放開事件入列開始計時，直到 GPU 完成新選取色的像素讀回，單位為毫秒。`page_ms` 另列各頁的延遲百分位數。 |

像素讀回需要在測試程式中允許讀取 drawable（`framebufferOnly=NO`）。每次都核對實際 drawable 是 2320 × 1496，且抽樣色符合目標頁面的側欄選取色。兩組點擊測試共用同一個探針和啟動順序。第一組直接執行 UI 並停用閒置回收，第二組啟用回收並透過 `--host` 指定的常駐程序啟動。略去 `--host` 可單獨比較兩種回收設定。略去 `--host` 和 `--probe` 可只跑離屏測試。

這些時間不包含視窗合成與螢幕掃描，也無法代表長時間動畫幀率或不同顯示卡的表現。程序 RSS、physical footprint 和收起後的連線持續性另由 [tray-memory-mac.py](../tray-memory-mac.py) 量測。

## RSS 檢查

測試版的 `clicks.split_compact.ui_bytes` 使用 `TASK_VM_INFO` 記錄 AppKit、Metal、第一幀和切頁時的程序用量，單位為位元組。探針有額外讀回開銷。正式判定使用原版核心和發行包的 UI，僅在常駐管理程序加入測試控制。

```sh
sh tools/mac-tray-lab.sh --trials 3 --crash --lifecycle --check-rss > samples.jsonl
```

所有核心跑完才檢查初次開啟和重開的每一輪。若任何穩定採樣的 UI RSS 達到 50,000,000 位元組，或該次整組程序 RSS 達到 100,000,000 位元組，指令會回傳非零狀態。結果保留在 JSONL，錯誤輸出逐一列出未通過的時段。移除 `--check-rss` 仍會記錄各階段數據。[最新量測](../../lab/mac-cold.md)

上一步會同時產生觀察用的管理程序和發行版 UI 副本。可用 `MIMO_SWAP_TIMING=1 python3 -B tools/mac-reopen.py --dist target/observed --swaps 5` 再測 5 次收起與重開。標準輸出記錄從測試端送出指令至狀態輪詢成功的時間，標準錯誤的 `PRESENT` 則從管理程序接受關閉舊視圖起計，到新選單或新視窗第一次回報就緒為止。單位為毫秒。
