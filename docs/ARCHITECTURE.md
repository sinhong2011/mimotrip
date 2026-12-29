# MimoTrip 架構

桌面和行動版共用節點解析與連線規劃。**Rust 規劃器決定使用哪個核心、生成什麼設定，平台負責啟動、授權、儲存與停止。** 真正的代理協定由 Xray-core、sing-box、mihomo 或 Rust Lite 處理。一般工作階段只執行其中一個傳輸核心，另可能有系統代理輔助程序、監督程序或偵錯工具。

```text
桌面       Blood UI ──→ Rust Session ──┐
            mimo-lite ──→ Profile ────┤
                                     ├─→ Mimo Engine ─→ 選定核心及設定
行動版     SwiftUI App ─→ EngineBridge ┤
         Packet Tunnel → EngineBridge ┘

桌面執行   Plan → 桌面進階規則與 TUN 設定 → 私有 stdin → 核心子程序
行動執行   App → 系統 VPN 啟動參數 → Packet Tunnel 重新規劃 → utun → Go 或 Rust
```

## 共用規劃器

1. 桌面由 [import.rs](../src/import.rs) 讀取內容及訂閱標頭，iOS 由 [Model.swift](../ios/App/Model.swift) 執行下載。網路錯誤、授權與大小檢查在平台入口處理。共享解析器接收文字，無須訂閱 URL 的網路存取能力。
2. [mimo_engine::import](../engine/src/lib.rs) 按來源選用[分享連結和 JSON 解析器](../engine/src/subscription.rs)或 [Clash 解析器](../engine/src/clash.rs)。僅擷取支援的節點欄位，最多 2 MiB、512 個節點。來源中的腳本、管理介面和整套路由不會直接成為執行設定。
3. `Request` 描述節點、模式、規則、入站、核心偏好、可用核心及 Xray 計量需求。[routing.rs](../engine/src/routing.rs) 產生有序規則。[adapters.rs](../engine/src/adapters.rs) 檢查傳輸、協定及安全設定能否轉換，再建立 `Plan { engine, config }`。直連模式不需要遠端憑證。
4. 自動選擇會在規劃階段依序檢查相容性，手動選擇只嘗試指定核心。這個過程沒有執行網路競速。啟動後的斷線不會自動換節點。[選擇次序及量測](../ENGINES.md)另列各模式的偏好。

進階規則、可用核心及特定作業系統的限制由桌面再加一層判斷。行動版也使用同一個 `Request`，但不會自動取得桌面的程序或 Geo 分流能力。

## 桌面執行路徑

### Blood 和 Rust 的邊界

[desktop/main.blood](../desktop/main.blood) 與[套件定義](../desktop/package.blood)連結 Cargo 產生的 `mimo` 靜態庫。[src/lib.rs](../src/lib.rs) 的 `Session` 管理設定、作業結果、系統代理還原及核心。Linux 與離線預覽直接在同一程序呼叫。Windows 由 [MimoTrip.exe](../src/windows_tray.rs)、macOS 由 [MimoTrip](../src/macos_tray.rs) 持有唯一的 `Session` 和執行鎖。

- macOS 主程序不建立 `NSApplication`。開啟時由 `MimoTrip-ui` 持有 Blood、Metal 視窗和選單列，收起時先退出這個程序，再啟動純選單的 `MimoTrip --mimo-menu`。兩種模式共用[原生選單](../src/tray.rs)，只接收有數量限制的顯示模型。主程序保留工作階段，持續檢查作業和核心，在選單開著時也能處理異常。崩潰後會回到選單，連續多次無法建立選單時會關閉工作階段。第二次執行只透過 Darwin 通知要求顯示，沒有節點資料。視窗的原生尺寸和位置用 AppKit 保存。
- [Mac Metal 後端](../tools/mac-render/README.md)在啟動完成後安裝應用程式選單。閒置時等所有 GPU 工作結束才回收多餘的 drawable，保留目前的顯示表面。記憶體讀數合計主程序、當前子程序、啟用中的系統代理輔助程序及核心監護程序的 RSS，另外顯示核心 RSS。

- [原生系統匣](../src/tray_dispatch.rs) 在獨立執行緒處理 Windows 選單。長時間打開選單時，主執行緒仍能監控核心和處理 UI 請求。選單只收到有限筆顯示名稱及操作狀態。代理啟停與系統代理切換會比對點擊時的狀態，避免執行已過時的切換。
- `MimoTrip-ui.exe` 和 `MimoTrip-ui` 經[共用的匿名管線協定](../src/ui_pipe.rs)送出動作、取得數值快照和短顯示字串。輸入限制為 2 MiB，主程序在讀取本文前先檢查長度。請求、回覆及選單事件有數量上限。管線不開放網路埠，不將工作階段寫到暫存檔。
- 收起送出動作 94，僅記住頁碼和視窗幾何資訊，隨後退出 Blood 子程序。未送出的草稿會消失。完成的操作仍留在主程序。再次開啟主程式只通知原執行個體重建視窗。主視窗正常關閉或選單退出才會結束整個工作階段。UI 意外終止時，核心與系統匣繼續運作。
- Windows 畫面使用[專案內的原生繪製器](../tools/win-render/raster.h)。Blood 繼續產生繪圖指令、操作排序、DPI 對齊及 DirectWrite 字形。Windows 執行緒集區分行繪製到一張 32 位元影像，主執行緒等繪製完成才交給 GDI。視窗重繪可以沿用上次畫面。此實作處理目前桌面版的不透明視窗、形狀、曲線及文字。日後加入點陣圖片、外部紋理或透明特效時，應先使用 D3D12 或擴充此路徑並補上畫面測試。
- 視窗和核心各自使用獨立的 Windows Job Object。核心的標準輸入與輸出由管線或空裝置接管，採用 `DETACHED_PROCESS` 免去額外主控台。程序記憶體顯示合計主程序、目前的 UI 和系統代理輔助程序的工作集，另列核心。多程序工作集可能重複計算共用頁面。

| 呼叫 | 契約 |
|---|---|
| `mimo_action(op, idx, ptr, len)` | 接收該次呼叫有效的 UTF-8 內容，最多 2 MiB。背景作業取得自有資料 |
| `mimo_number(key)` | 取得數值、狀態或待處理的系統匣事件 |
| `mimo_display(key, idx, dst, len)` | 寫入呼叫者提供的緩衝區，回傳寫入的位元組數，截斷時保持 UTF-8 字元邊界 |

修改動作編號、顯示欄位或導覽時，請一起檢查 Blood 呼叫端、Rust 對應分支和[互動測試](../desktop/interaction_tests.blood)。跨執行緒不要保存來自 Blood 的裸指標。

### 設定、核心和停止順序

- `Profile` 保存當前清單、選擇、偏好與歷史來源。相同訂閱更新會嘗試以正規化的出站設定保留選擇。桌面主程式與[命令列啟動器](../src/lite.rs)讀取同一個[保險庫](../src/vault.rs)，使用同一把使用者執行鎖。
- [policy.rs](../src/policy.rs) 擴充程式、Geo 與最終動作規則，保留輸入順序。它會檢查需要的本機資料檔和基礎清單，將使用到的檔案複製到核心暫存目錄。規則屬性由核心判讀。GeoIP 與 CIDR 不因比對而強制做 DNS 查詢。
- [desktop_tun.rs](../src/desktop_tun.rs) 在使用者選用 TUN 時加入虛擬介面、DNS 與路由設定。啟動前另驗證權限及支援的核心檔案。普通混合埠仍保留。受限組合見 [TUN 指南](../lab/tun.md)與[規則驗證](../lab/policy.md)。
- [engine_runtime.rs](../src/engine_runtime.rs) 處理不同執行檔的參數、環境和工作目錄。[runtime.rs](../src/runtime.rs) 將 JSON 送入私有標準輸入管線，管理子程序、埠歸屬、啟動期限與資源釋放。傳送完成後不再需要原本的設定緩衝區。核心執行期間仍會持有連線所需資料。
- 切換核心時先規劃新設定，再決定是否需停止舊程序。需要換程序時使用相同埠，失敗會嘗試重新啟動舊核心。此操作會中斷既有連線。對照[工作階段測試](../src/session_tests.rs)。
- 手動啟用系統代理時，[lease.rs](../src/lease.rs) 啟動同層的 `mimo-lite` 作為輔助程序，透過管線協調[Windows](../src/system_proxy.rs) 或 [macOS / GNOME](../src/desktop_proxy.rs) 的變更。停止或管線關閉時核對並嘗試復原，避免覆蓋後續人工修改。兩個程序同時失效時仍可能需要手動處理。

### 可選觀察功能

| 資料 | 收集與限制 |
|---|---|
| [流量](../src/traffic.rs) | 桌面新設定及舊設定缺少 `metered` 欄位時預設開啟。先選擇核心，僅 Xray-core 透過回環統計埠提供本機入站計數。約每秒取樣、32 筆速率與 5 × 32 格熱度，門檻為每秒 1 KiB、32 KiB、256 KiB、1 MiB。小流量可能在連線結束後才反映 |
| [應用程式日誌](../src/activity.rs) | 常駐程序在記憶體保留最近 64 筆事件、UTC 時間與錯誤標記，儲存前檢查內建訊息格式。介面[按類型和關鍵字篩選](../desktop/activity.blood)，複製範圍與顯示結果一致 |
| 目的地 | 從 Xray 子程序的標準輸出管線解析本機入站接受紀錄。最多 128 個主機或 IP，停止時清除。計數與 HTTP 請求數或遠端成功次數有別 |
| [HAR](../src/har.rs) | 從使用者提供的封存檔逐筆抽出摘要，不重播請求 |
| [即時 HTTPS](../src/inspect.rs) | 另啟動[獨立工具](../tools/mimo-inspect.py)，以逐行事件和控制管線提供單一測試端點的斷點與改寫，未接管主要代理埠 |
| [程序記憶體](../src/memory.rs) | Windows 使用工作集，macOS / Linux 使用 RSS。介面和核心分開計量，不能把其中一項當作整套程式的用量 |

## iPhone 與 iPad 執行路徑

[0.3.0 Build 6](../ios/project.yml) 有三個隨 App 安裝的目標。主程式和通道負責代理工作，小工具按系統排程顯示狀態。另有獨立 UI 測試目標。[預覽版](../ios/preview.yml)只有主程式，模擬器與預覽版均不啟動 VPN。

| 目標 | 職責 |
|---|---|
| [MimoTrip](../ios/App/MimoTrip.swift) | 管理清單、Keychain、匯入、選擇、規則及 VPN 授權。先用 [EngineBridge](../ios/Core/Engine.swift) 驗證，再把本次選定的核心、節點、模式和規則交給系統 |
| [MimoTunnel](../ios/Tunnel/PacketTunnelProvider.swift) | 在序列佇列處理生命週期。[TunnelPlan](../ios/Tunnel/Xray.swift) 重新規劃，系統套用網路設定後比對本次 utun 介面及描述符，再啟動選定的核心。世代編號避免已取消的啟動回呼重新啟動通道 |
| [MimoStatus](../ios/Widgets/MimoStatus.swift) | 由 WidgetKit 顯示小工具、鎖定畫面即時動態與動態島內容。只取得狀態摘要與活動欄位，沒有代理核心、節點庫或 VPN 控制介面 |

完整工程以 XcodeGen 從 YAML 產生。三個目標使用同一開發團隊、各自的識別碼與描述檔，並共用 `$(AppIdentifierPrefix)$(MIMO_IDENTIFIER).status` 鑰匙圈群組。主程式與通道另需 Packet Tunnel 權限。預設識別碼、建置工具與測試分層見 [iOS 指南](../ios/README.md)。

### 匯入、更新與智慧群組

1. [相機辨識](../ios/App/ImportScanner.swift)取得單一 QR 碼後停止掃描。[檔案、相片與貼上](../ios/App/ImportSource.swift)只讀取使用者選取或授權的內容。相片用最長邊 2,048 像素的縮圖辨識，若有多份不同結果會拒絕匯入。HTTPS 網址先顯示主機，需按「下載並預覽」才透過暫時工作階段取回內容。
2. [ImportDraft 與 SubscriptionChange](../ios/App/NodeIndex.swift)保存已預覽的節點快照、原來源與節點識別碼順序。確認時核對來源及識別碼，直接套用快照。依 `link` 去重並沿用相同連線設定的識別碼，保留仍有效的收藏與最近選擇。只允許本機清單追加本機節點。訂閱手動更新，失敗保留原清單。
3. [智慧群組](../ios/App/SmartGroups.swift)保存協定、比對欄位和包含／排除字詞。[節點頁](../ios/App/NodeBrowser.swift)依當前清單重新比對，再套用搜尋、收藏和協定篩選。切換群組會清除批次測試結果和其他篩選條件，不改目前連線節點。群組沒有傳給核心，也不會觸發背景探測。
4. [節點詳情](../ios/App/NodePreview.swift)以全域模式分別測試四個核心能否產生設定。[相容副本](../ios/Core/Profiles.swift)只適用於帶自訂 `spiderX` 的 VLESS REALITY。把該欄改成 `/` 後再經 Rust 解析，核對其餘出站設定不變且 sing-box、mihomo 均能規劃，才讓使用者確認追加。自動選核心不會代為改寫原節點。

### 儲存與狀態同步

| 資料 | 寫入與讀取方式 |
|---|---|
| [私人清單](../ios/App/Model.swift) | 手動儲存後，主程式以 `WhenUnlockedThisDeviceOnly` 保留節點、來源、規則、收藏與群組。只有這台裝置解鎖時能讀取。訂閱更新與群組套用不會自動覆寫鑰匙圈副本 |
| [共用狀態](../ios/Core/ConnectionStatus.swift) | 日常版通道啟停時發布，主程式收到 VPN 狀態異動、回前景或持續前景連線時再核對。使用 `AfterFirstUnlockThisDeviceOnly`，只有起始時間、核心、模式和檢查時間四個欄位。超過 15 分鐘標記待確認 |
| [即時動態](../ios/Core/MimoActivity.swift) | 使用者啟用並獲系統允許後，由主程式在前景請求。若開啟流量計量，可另帶上下傳總計，前景取樣觸發的更新間隔至少 30 秒。背景更新與小工具排程可能延遲 |

[系統整合](../ios/App/SystemIntegration.swift)依本次連線時間核對通道發布的核心及模式。捷徑和固定頁面連結只負責導覽。[QR 分享](../ios/App/ImportShare.swift)則會展示實際憑證，需另行確認，60 秒後或離開作用中狀態即隱藏。

### 跨語言資料

- [Swift 端的節點結構](../ios/Core/Profiles.swift)保留舊資料的 `link` 欄位。舊資料可為 URI，新匯入資料為單一正規化出站 JSON。兩種內容都可能包含憑證。
- [C 標頭](../engine/include/MimoEngine.h)與 [Rust 橋接](../engine/src/bridge.rs)定義 `mimo_command_v1` 和 `mimo_release_v1`。呼叫者借出輸入緩衝區，對非空結果恰好釋放一次。請區分 4 MiB 指令封包上限、2 MiB 訂閱上限，及通道規劃時單節點 64 KiB 和規則 128 KiB 的限制。
- [GoEngines.swift](../ios/Tunnel/GoEngines.swift) 使用[共用 Go 靜態庫](../ios/tools/gomobile/README.md)啟動 Xray-core、sing-box 或 mihomo，以避免同一執行檔引入多個 Go 執行環境。[RustLite.swift](../ios/Tunnel/RustLite.swift) 處理 Rust 後端。日常版 App 只連結 Mimo Engine，傳輸程式庫連結至擴充。

### 計量與測試邊界

行動版開啟計量且在前景連線時，App 約每秒以 `stats` 訊息讀取通道的 `up`、`down`、`engine`、`footprint` 與 `peak`。流量依 utun 介面計數，和桌面 Xray 入站統計的口徑不同。記憶體使用 Mach 實體記憶體讀值，VPN 擴充的峰值可能涵蓋該程序先前的活動。主程式另外量測自身，畫面只保留最近 32 筆。

在 macOS 執行 `sh ios/tools/test-host.sh` 可驗證解析與相容副本、清單、智慧群組、規則及摘要時效。這些測試不需要簽署或連接裝置。[UI 測試](../ios/UITests/MimoTripUITests.swift)的合成 QR 碼不經實體鏡頭，動態島案例只在指定模擬器產生畫面。[實機紀錄](../lab/IOS-WAN-0.3.md)區分開發簽署版與獨立測試版。

[四核心測試](../engine/src/bench.rs)透過本機 SOCKS5 驗證 TCP、UDP 內容。[實機回環測試](../lab/RELEASE-0.3.md)另以實際 utun 和單一路由驗證轉發。[外網實驗](../lab/wan.md)使用獨立的編譯旗標與工具，不能由前兩種測試推論全域路由、DNS、IPv6、長時間用量或耗電。相關資料處理和復原方式見[安全說明](../SECURITY.md)。

[手動出口診斷](CONNECTION-CHECK.md)只檢查指定路由及站點，規則模式可能直連。[WAN 圖表](WAN-CHART.md)離線處理分輪取樣，不接續不同輪次的計數器。兩者均無法由局部觀察證明整台裝置的所有請求都經過指定節點。
