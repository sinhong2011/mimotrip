# Windows 與 M1 Pro 的前景及系統匣記憶體

**本輪 Windows 四核心的前景工作集都低於 100 MB。** 以每種核心各三輪的中位數計，最低是 Rust Lite 的 64.99 MiB，最高為 sing-box 的 90.36 MiB（94.75 MB）。這是單一前景視窗、單一回環連線的實測值。沒有設定記憶體上限，也沒有強制清空工作集。

[測試數據、畫面差異與執行檔雜湊](foreground-samples.json)包含 Windows 各輪的各程序數值及 macOS 的三輪彙整。以下皆為 MiB，1 MiB 等於 1,048,576 位元組。

## Windows x64

| 核心 | 顯示時核心 | 顯示總計 | 收起總計 | 重開總計 | 顯示私有工作集 | 收起私有工作集 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 未啟動 | — | 56.03 | 10.51 | 56.30 | 18.25 | 1.17 |
| Rust Lite | 7.70 | 64.99 | 18.82 | 64.65 | 19.69 | 2.21 |
| Xray | 22.25 | 79.49 | 33.34 | 79.29 | 25.72 | 8.16 |
| mihomo | 27.35 | 84.80 | 38.50 | 84.40 | 27.17 | 9.62 |
| sing-box | 33.06 | 90.36 | 44.19 | 90.08 | 28.85 | 11.38 |

工作集合計包含常駐程序、開著的 UI 及作用中的核心。工作集可能重複計入共用頁。私有工作集只計獨占的實體頁面，私有認可量另見數據檔。顯示總計是三次各 3.3 秒採樣的中位數，沒有把它當作全程峰值。十二個已啟動核心的單輪前景工作集中位數，最高為 90.617 MiB。

### 省下的空間

- 同機 144 DPI、1740 × 1122 像素下，[上版分離式 D3D12](blood-memory.md)空載前景 223.637 MiB，新版為 56.031 MiB，約減少 75%。一次逐頁檢查上版 UI 工作集時，約 63 MiB 為程式與 DLL 映像，49 MiB 為映射頁，101 MiB 為私人配置。此為單次分類觀測，沒有將所有頁面歸因到同一項資源。
- [Windows 繪製程式碼](../tools/win-render/raster.h)沿用 Blood 0.0.26 的佈局、圖元順序、DPI 對齊、DirectWrite 及 ClearType。預設由 CPU 分行繪製到一張原尺寸影像，透過 GDI 交給視窗。保留 2048 × 2048 字圖容量。核心沿用標準管線和 Job Object，使用獨立於主控台的啟動方式。這輪不再產生額外的 conhost.exe。
- 目前針對 MimoTrip 使用的不透明視窗、形狀、曲線與文字。若大尺寸、高更新率或低功耗 CPU 上的繪製反應不理想，可以完全退出，在 PowerShell 執行 `$env:MIMOTRIP_RENDERER = 'gpu'` 後重新啟動，沿用 D3D12。從未設定變數的環境開啟即可回到預設。原生 GPU 後端也保留了外部紋理等功能。

### 畫質與反應

以[畫面比對](../tools/win-render/compare.py)檢查 11 頁，各渲染灰階與 ClearType 一次，兩個後端的 PNG 皆為 2320 × 1496。只遮罩首頁會隨程序改變的記憶體數字。22 組比對中，單一色彩通道最大誤差為 3／255，最差頁面平均絕對誤差為 0.014712／255。兩個後端的顏色內插及漸層抖動仍有少量取整差異。

| 測項 | P50 | P95 | P99 | 最大 |
| --- | ---: | ---: | ---: | ---: |
| 總覽離屏重繪 | 4.29 ms | 5.43 ms | 6.09 ms | 6.74 ms |
| 路線地圖離屏重繪 | 9.40 ms | 10.77 ms | 11.43 ms | 12.08 ms |
| 側欄切頁至選取狀態畫出 | 8.21 ms | 15.32 ms | 20.30 ms | 20.79 ms |

- 每頁預熱 5 次，再重繪 120 次，包含文字塑形，未計入 Blood 版面配置、程序通訊、畫面提交與螢幕延遲。地圖是這輪最耗時的一頁。
- [切頁測試](../tools/win-render/interact.py)透過隔離桌面實際開啟視窗，在總覽、節點、訂閱、流量和地圖間切換。預熱後 100 次皆觀測到正確選取色。測量從放開按鈕到選取像素更新，含訊息和繪製，不含螢幕掃描。移動、按下、放開各相隔 35 ms。另一次讓三個事件零間隔送達的合成測試曾等不到預期選取色，尚未確認原因。
- 測試沒有量測長時間 CPU、電池、4K 最大化或高更新率螢幕。CPU 繪製會增加部分重繪工作，不保證在所有硬體或負載下達到固定幀率。大型訂閱、TUN、系統代理輔助程序和 HTTPS 擷取也可能使總用量增加。

## MacBook Pro · M1 Pro

macOS 27.3 arm64，Blood/Metal 視窗 2320 × 1496。總計包含 GUI、核心及守護程序。RSS 是駐留頁面，physical footprint 為 macOS 對程序計入的實體記憶體負擔。不同平台的計量定義各異。

| 核心 | 顯示時核心 RSS | 顯示總 RSS | 收起總 RSS | 重開總 RSS | 顯示 footprint | 收起 footprint |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Rust Lite | 5.19 | 99.63 | 100.05 | 100.55 | 65.61 | 59.97 |
| Xray | 27.16 | 121.92 | 122.98 | 123.45 | 77.96 | 72.06 |
| mihomo | 34.25 | 128.75 | 129.39 | 129.89 | 81.44 | 75.08 |
| sing-box | 38.84 | 134.13 | 134.67 | 135.19 | 76.88 | 70.80 |

本頁記錄改版前的 Mac，當時仍保留 UI 程序。新版收起時終止 UI，請參閱[新版實測](mac-tray.md)。收起後 footprint 下降約 5.6–6.4 MiB，RSS 沒有明顯下降。[Mac 量測工具](../tools/tray-memory-mac.py)在獨立測試副本加入選單命令與 AppKit 視窗狀態觀測。三輪每階段各採樣 3.3 秒，採用 proc_pid_rusage。AppKit 確認了顯示、隱藏與恢復，SSH 工作階段沒有取得鍵盤焦點。測試控制程式碼沒有加入發行包。

## 測試範圍與重現

每輪都使用全新資料夾，只放指定核心，透過直連模式及單一 SOCKS5 TCP 連線傳送本機回音。未啟用系統代理，沒有使用外部節點。Windows 每輪兩次正常收起與一次強制關閉 UI。確認實際核心檔案、原程序存活及還原後仍在同一條連線回應。Windows 180／180、Mac 84／84 次回音通過。這些結果不能推論真實跨境流量或長期高負載峰值。

Windows 需要 Python、pywin32、Pillow 和 NumPy。在完整建置後執行以下指令。

~~~powershell
python -I -B tools/tray-memory.py --cycles 2 --trials 3 --crash
foreach ($engine in 'rust-lite','xray','mihomo','sing-box') {
    python -I -B tools/tray-memory.py --engine $engine --cycles 2 --trials 3 --crash
    python -I -B tools/tray-memory.py --engine $engine --lifecycle
}
python -I -B tools/win-render/compare.py --cleartype --replay
python -I -B tools/win-render/compare.py
python -I -B tools/win-render/interact.py
~~~

M1 Pro 需有圖形登入工作階段、Apple Silicon 版本的各核心及已準備的編譯工具鏈。

~~~sh
python3 tools/tray-memory-mac.py --cores dist/cores --trials 3
~~~
