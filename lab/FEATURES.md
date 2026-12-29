# MimoTrip 功能盤點與版本差距

比較基準為[桌面 0.3.0](../README.md)與 iPhone／iPad 0.2.1（4）。iOS 0.3.0（5） 的新增功能另列於文末。六個參考專案為本機原始碼快照，連結固定到查閱的提交與行號。這是程式碼盤點，未執行這六款軟體，也未以它們的記憶體表現做排名。

**建議優先處理桌面收起視窗後的記憶體，以及訂閱更新後能否保留原有的選擇。** 前者對應長時間掛代理的使用方式，後者可避免節點改名、排序或故障後誤選。接著讓每次測試顯示「測到哪裡、經過哪條路、何時測量」，才適合做自動切換。

## 先分清楚三件事

- [Mimo Engine 選擇器](../engine/src/lib.rs#L88-L169)按照協定、規則、入口與可用核心，選出 Xray-core、sing-box、mihomo 或 Rust Lite 的一個執行計畫。這個「自動」決定用哪個核心，並未在眾多伺服器中找出最快節點。
- [桌面延遲](../src/import.rs#L207)量到節點的 TCP 握手。[HTTPS 測試](../src/lib.rs#L1202)經本機代理入口，規則模式下測試網址可能直連。UDP 回環測試只用來驗證傳輸能力。三種結果須分欄，不能合併為「網速」。
- [桌面規則](../src/policy.rs#L81-L163)只控制進入代理或 TUN 的流量。iOS 通道透過 Packet Tunnel 提出路由。兩者都沒有 LuLu 那種在未知程式首次連線時暫停並詢問的系統內容過濾器。

## 1　匯入、維護訂閱與挑選節點

| 工作流程與參考實作 | 桌面 0.3.0 | iOS 0.2.1 | 可落地的下一步 |
|---|---|---|---|
| [Karing 將多個來源併入指定群組](https://github.com/KaringX/karing/blob/04d402495bb3e276ad6d189729e9c1f580cb8289/lib/screens/my_profiles_merge_screen.dart#L270-L280)，可配置[篩選、更新間隔及更新後測試](https://github.com/KaringX/karing/blob/04d402495bb3e276ad6d189729e9c1f580cb8289/lib/screens/my_profiles_edit_screen.dart#L210-L226) | [最多 16 組](../src/lib.rs#L92-L124)，可切換及手動更新。單次 2 MiB、512 節點 | 單一來源，匯入成功替換原清單 | 先預覽新增、移除、重複、略過數量。重新整理時按穩定節點識別保留選擇，避免只用名稱或列號 |
| [v2rayN 訂閱工作流程](https://github.com/2dust/v2rayN/blob/c522e34b063e47d53c8f10f60d83f59641a9e4af/v2rayN/ServiceLib/ViewModels/SubscriptionWorkflowViewModel.cs#L8-L26)可選是否經代理、測試、排序、清除失敗項 | [顯示提供端回傳的用量、到期日和更新間隔](../src/import.rs#L26-L80)，未依間隔自動執行 | 可匯入 HTTPS 訂閱，未提供同等來源管理 | 排程預設關閉，保留上次成功版本。逾時的節點先標記，連續失敗才提出移除建議，避免一次斷網清空清單 |
| [v2rayN TCP、實際延遲、UDP 與吞吐測試](https://github.com/2dust/v2rayN/blob/c522e34b063e47d53c8f10f60d83f59641a9e4af/v2rayN/ServiceLib/ViewModels/ProfilesViewModel.cs#L172-L201)及[停止測試](https://github.com/2dust/v2rayN/blob/c522e34b063e47d53c8f10f60d83f59641a9e4af/v2rayN/ServiceLib/ViewModels/ProfilesViewModel.cs#L749-L785) | [搜尋名稱、主機或協定](../src/lib.rs#L344-L358)，手動測當前節點。Hysteria2 不做 TCP 測試 | 單一節點的 TCP 握手 | 批次工作限制並行數，可取消。逾時、未測、UDP 不適用分開顯示。吞吐測試先告知流量成本 |
| [Clash Verge Rev 自訂測試網址](https://github.com/clash-verge-rev/clash-verge-rev/blob/78704e92e8b922e36d1fb937057e77259b5ddb09/src/components/test/test-viewer.tsx#L65-L99)與 [FlClash 依路由版本檢查舊結果](https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/providers/routed_probe.dart#L457-L503) | 固定 HTTPS 204 端點，無一組自訂測站 | 介面只有 TCP 測試，另有實驗室工具 | 顯示 UTC 測試時間、出站模式和端點。切節點時將舊結果標記過期，晚到的回應不能覆蓋新節點 |
| [v2rayN 最低延遲、故障備援、輪詢與最低負載](https://github.com/2dust/v2rayN/blob/c522e34b063e47d53c8f10f60d83f59641a9e4af/v2rayN/ServiceLib/ViewModels/AddGroupServerViewModel.cs#L87-L106)，[Karing 自訂 URL 測試群組](https://github.com/KaringX/karing/blob/04d402495bb3e276ad6d189729e9c1f580cb8289/lib/screens/urltest_group_custom_screen.dart#L266-L292) | 手選單一節點，支援[切換執行中核心](../src/lib.rs#L443-L488)並嘗試回復 | 切換核心、節點前需斷線 | 先提供同群組「建議切換」，列出可用性與延遲差。若日後自動切換，須設最短停留時間、失敗門檻及退出按鈕 |
| [Clash Verge Rev 代理鏈順序編輯](https://github.com/clash-verge-rev/clash-verge-rev/blob/78704e92e8b922e36d1fb937057e77259b5ddb09/src/components/proxy/proxy-chain.tsx#L37-L54) | 單節點出站 | 單節點出站 | 進階需求可先做雙跳預覽，明示入口與末端、拒絕循環。核心不支援時應拒絕套用，不能默默改為單跳 |

## 2　判斷流量走向與管理規則

| 工作流程與參考實作 | 桌面 0.3.0 | iOS 0.2.1 | 可落地的下一步 |
|---|---|---|---|
| [Karing 顯示命中的規則、代理鏈、遠端規則集狀態](https://github.com/KaringX/karing/blob/04d402495bb3e276ad6d189729e9c1f580cb8289/lib/screens/diversion_rule_detect_screen.dart#L358-L428) | 可編輯、排序、驗證語法，支援程式及 Geo 規則 | 基本網域及 CIDR 分流 | 先做離線試算，指出第一條命中規則、行號與預設動作。若缺少 IP 或程序資料，回報無法判斷。實際核心命中另列 |
| [Clash Verge Rev 由連線建立網域、來源、目的或程式規則](https://github.com/clash-verge-rev/clash-verge-rev/blob/78704e92e8b922e36d1fb937057e77259b5ddb09/src/components/connection/connection-rule-dialog.tsx#L48-L67)，[Clash Party 驗證規則欄位](https://github.com/mihomo-party-org/clash-party/blob/7926ddd8bc26e4a13f8657d607f83909bbf142f0/src/renderer/src/components/profiles/edit-rules-modal.tsx#L749-L772) | 可從 Xray 主機排行與 HAR 帶入草稿 | HAR 為離線檢視，沒有即時連線表 | 先確認範圍是單一網域或含子網域，預覽遮蔽既有規則的結果，再由使用者確認 |
| [Clash Party 規則來源格式、URL 與間隔](https://github.com/mihomo-party-org/clash-party/blob/7926ddd8bc26e4a13f8657d607f83909bbf142f0/src/renderer/src/components/resources/rule-provider-editor-modal.tsx#L29-L104)，[覆寫層支援 YAML、JavaScript](https://github.com/mihomo-party-org/clash-party/blob/7926ddd8bc26e4a13f8657d607f83909bbf142f0/src/renderer/src/components/override/override-item.tsx#L156-L173) | 靜態規則及內附 Geo 資料。Clash 匯入只轉換支援的節點 | 基本規則，不載入任意腳本 | 先做可停用的純資料規則集，顯示來源、筆數、更新時間與驗證結果。保留舊版供回復，無須引入腳本執行環境 |
| [Karing 分別測試直連和代理 DNS](https://github.com/KaringX/karing/blob/04d402495bb3e276ad6d189729e9c1f580cb8289/lib/screens/dns_auto_setup_screen.dart#L284-L322)，[Clash Verge Rev 編輯 nameserver-policy 和 hosts](https://github.com/clash-verge-rev/clash-verge-rev/blob/78704e92e8b922e36d1fb937057e77259b5ddb09/src/components/setting/mods/dns-viewer.tsx#L71-L113) | [TUN 由 sing-box 或 mihomo 處理 DNS](../src/desktop_tun.rs#L26-L111)，使用固定 DoH 策略 | 通道指定 1.1.1.1 與 1.0.0.1 | 優先提供唯讀的解析路徑和啟動檢查。只有使用者明確測試時才發查詢，不以設定值宣稱已防洩漏 |
| [FlClash 依 Wi-Fi 名稱設定排除清單](https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/config/on_demand.dart#L308-L359)，[Clash Party PAC 編輯](https://github.com/mihomo-party-org/clash-party/blob/7926ddd8bc26e4a13f8657d607f83909bbf142f0/src/renderer/src/components/sysproxy/pac-editor-modal.tsx#L7-L30) | 手動切換系統代理或 TUN，沒有 PAC 編輯器 | 使用者手動啟停 VPN | 先做網路狀態提醒。自動按需連線須另驗各平台權限與喚醒行為，不能只靠 Wi-Fi 名稱判定網路可信 |

## 3　即時連線、流量與應用程式存取

| 工作流程與參考實作 | 桌面 0.3.0 | iOS 0.2.1 | 可落地的下一步 |
|---|---|---|---|
| [Karing 依協定、主機、程序篩選](https://github.com/KaringX/karing/blob/04d402495bb3e276ad6d189729e9c1f580cb8289/lib/screens/net_connections_filter_screen.dart#L71-L104)，[v2rayN 關閉指定連線](https://github.com/2dust/v2rayN/blob/c522e34b063e47d53c8f10f60d83f59641a9e4af/v2rayN/ServiceLib/ViewModels/ClashConnectionsViewModel.cs#L16-L45) | [Xray 可選擷取最多 128 個目的地主機及次數](../src/runtime.rs#L165-L198)。無單條存活狀態與終止控制 | 通道提供介面流量合計 | 先讓支援列舉的核心提供連線列表，只在頁面開啟時輪詢。終止前以核心工作階段和連線 ID 雙重確認 |
| [Clash Party 由實際連線彙整來源、規則、群組與出口](https://github.com/mihomo-party-org/clash-party/blob/7926ddd8bc26e4a13f8657d607f83909bbf142f0/src/renderer/src/components/network/network-topology.tsx#L66-L115) | [離線路線圖](../desktop/map.blood)由人選擇起訖地 | 同樣為手選地點 | 另設「實際出站」檢視，每列只顯示核心回傳的欄位。來源不足就標示未知，避免把示意線當實測封包路徑 |
| [Clash Party 多日主機、來源 IP、出站和程序統計](https://github.com/mihomo-party-org/clash-party/blob/7926ddd8bc26e4a13f8657d607f83909bbf142f0/src/renderer/src/pages/traffic.tsx#L192-L205)，[FlClash 日週月日曆區間](https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/models/usage_period.dart#L7-L25) | [Xray 即時 32 個取樣、峰值和熱度圖](../src/traffic.rs#L45-L76)，無跨次歷史 | 前景計量保留近期速率，通道回報記憶體和總流量 | 選擇性保存每日上下載總量，預設不保存主機、程序與時間明細。區分本機累計和訂閱提供者的計費流量 |
| [LuLu 暫停新連線等待答覆](https://github.com/objective-see/LuLu/blob/e6ebfb9a26bd7bf64e2eda4eeccbd0d0da871025/LuLu/Extension/FilterDataProvider.m#L19-L27)，顯示[簽章資訊](https://github.com/objective-see/LuLu/blob/e6ebfb9a26bd7bf64e2eda4eeccbd0d0da871025/LuLu/App/SigningInfoViewController.m#L22-L65)，可選[規則範圍和有效期限](https://github.com/objective-see/LuLu/blob/e6ebfb9a26bd7bf64e2eda4eeccbd0d0da871025/LuLu/App/AlertWindowController.m#L796-L866) | 有 PROCESS-NAME／PATH，核心和系統版本限制見[策略說明](policy.md)。沒有首連詢問 | 無單一應用程式層級的攔截 | 先做只在本次工作階段有效的手動規則與到期提醒。若要真正的首連暫停，應另作平台能力評估，不能靠事後日誌實現 |
| [LuLu 名單變更檢查](https://github.com/objective-see/LuLu/blob/e6ebfb9a26bd7bf64e2eda4eeccbd0d0da871025/LuLu/Extension/BlockOrAllowList.m#L49-L107)及[目的網址、主機比對](https://github.com/objective-see/LuLu/blob/e6ebfb9a26bd7bf64e2eda4eeccbd0d0da871025/LuLu/Extension/BlockOrAllowList.m#L275-L336) | 可寫網域及 IP 的 DIRECT／PROXY／REJECT 規則，沒有獨立名單管理 | 逐條設定基本分流 | 區分「允許連線」和「直連」。允許名單不應自行改變既有代理路徑。匯入前要列出重複、衝突和無效行 |
| [FlClash 偵錯模組與腳本操作](https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/config/mitm_module_actions.dart#L26-L50) | [離線 HAR 摘要](../src/har.rs)，另有[指定單一主機的測試用 HTTPS 工具](../lab/inspect/README.md) | 離線 HAR，上限 8 MiB、10,000 筆 | 優先提升遮罩、篩選及對照兩次 HAR。維持即時偵錯獨立啟動，不把代理流量自動送進偵錯器 |

## 4　長時間掛機、快捷操作與復原

| 工作流程與參考實作 | 桌面 0.3.0 | iOS 0.2.1 | 可落地的下一步 |
|---|---|---|---|
| [Clash Verge Rev 的延時設定](https://github.com/clash-verge-rev/clash-verge-rev/blob/78704e92e8b922e36d1fb937057e77259b5ddb09/src/components/setting/mods/lite-mode-viewer.tsx#L27-L49)及[銷毀、重建主視窗](https://github.com/clash-verge-rev/clash-verge-rev/blob/78704e92e8b922e36d1fb937057e77259b5ddb09/src-tauri/src/core/lightweight.rs#L170-L201) | [收至系統匣](../desktop/main.blood#L319)仍保留 UI。[mimo-lite](../src/lite.rs#L20-L33)需要另啟並解鎖保險庫 | 主 App 與 VPN 擴充分離，無桌面系統匣 | 讓代理工作階段獨立於繪圖資源。優先釋放隱藏頁面、字型與 GPU 快取，避免流程中重啟核心或再次要求密碼 |
| [Clash Verge Rev 群組虛擬列表](https://github.com/clash-verge-rev/clash-verge-rev/blob/78704e92e8b922e36d1fb937057e77259b5ddb09/src/components/profile/grouped-virtual-list.tsx#L10-L35)與 [FlClash 依路由節流、冷卻重試](https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/providers/routed_probe.dart#L250-L301) | 有搜尋和頁面顯示，未量化大量節點捲動及背景重繪成本 | 使用 SwiftUI，前景才繪製趨勢 | 以 512 個合成節點建立固定測資，量測可見列數、捲動掉幀、收起後 CPU 與恢復時間，再決定哪些資源要延後建立 |
| [FlClash 快捷鍵呼叫模式、代理、延遲、更新及複製環境變數](https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/manager/hotkey_manager.dart#L121-L157) | [系統匣選單](../src/tray.rs)已有多項動作，無同等自訂全域快捷鍵 | App 內選單 | 先提供顯示主視窗、複製本機位址、開啟節點三個低風險動作。回報按鍵衝突，避免熱鍵無提示改系統路由 |
| [Clash Verge Rev 依排程或內容變更備份](https://github.com/clash-verge-rev/clash-verge-rev/blob/78704e92e8b922e36d1fb937057e77259b5ddb09/src/components/setting/mods/auto-backup-settings.tsx#L20-L38)，[v2rayN WebDAV](https://github.com/2dust/v2rayN/blob/c522e34b063e47d53c8f10f60d83f59641a9e4af/v2rayN/ServiceLib/ViewModels/BackupAndRestoreViewModel.cs#L5-L17)，[Karing 區域網路傳送備份](https://github.com/KaringX/karing/blob/04d402495bb3e276ad6d189729e9c1f580cb8289/lib/screens/backup_and_sync_lan_sync_screen.dart#L141-L177) | [密碼加密保險庫](../src/vault.rs)，手動儲存、解鎖 | 本機鑰匙圈，手動儲存 | 先提供加密檔本機匯出、預覽內容與還原前快照。預設只匯出偏好和規則，含訂閱或連線憑證須獨立確認。延後常駐網路服務 |

## iOS 0.3.0 Build 6

新增智慧群組、QR 解碼後的確認步驟、核心相容性檢查與相容副本、出口診斷、App Intents、動態島和小工具。功能邊界與驗收狀態見 Build 6 測試和 iOS 工具比較。

## iOS 0.3.0 Build 5 新增功能

以下功能已納入 iPhone 與 iPad 安裝包。模擬器已驗證匯入入口、收藏篩選、QR 顯示與隱藏、規則命中和頁面導航。實機已檢查安裝與啟動。右欄包含後續裝置與邊界測試，未逐項完成。

| 功能 | 實作範圍 | 建議驗收 |
|---|---|---|
| 節點 | 收藏、最近使用、協定篩選、名稱或延遲排序、可取消批次 TCP 測試、手動選取最快 | 取消後不再改排序，逾時與 UDP 節點不視為零毫秒，選取前不自動切斷通道 |
| 匯入 | QR 碼、剪貼簿、本機檔案、去重、本機追加 | 追加不清空原始來源，同名不同憑證可分辨。失敗時不改動舊清單 |
| 訂閱 | 額度、到期、建議更新間隔及手動更新前的差異預覽 | 缺少提供端標頭時不顯示估算值，更新失敗可繼續使用前版。建議間隔不代表背景排程 |
| 分流 | 規則試算、網域黑白名單與衝突處理 | 測試完全匹配、子域邊界、IP、預設動作和衝突優先序，區分離線推算和通道實測 |
| iPad | 圓角側欄 | 橫向、直向、分割視窗及放大文字下仍能選取所有頁面，保留原有節點與草稿 |

## 低記憶體驗收建議

1. 同一裝置、同一核心及節點，依序記錄空閒前景、開啟流量頁、收起 60 秒、重新開啟和獨立命令列版。每組至少三輪，分列中位數與峰值。桌面分開列 GUI、核心和輔助程序，同時註明加總可能重複計算共享頁面。
2. 保持一條回環傳輸，收起再恢復視窗 20 次。檢查核心 PID 不變、傳輸持續、規則與選擇不遺失、記憶體無逐輪攀升。若系統匣不可用，保留可見視窗。
3. iPhone 與 iPad 各自分開計算主 App 和擴充的記憶體。比較相同傳輸量及等長空閒段。僅以 CPU 或 RAM 降低，無法認定省電。

## 原始碼快照


- [v2rayN `c522e34b063e`](https://github.com/2dust/v2rayN/tree/c522e34b063e47d53c8f10f60d83f59641a9e4af)
- [Karing `04d402495bb3`](https://github.com/KaringX/karing/tree/04d402495bb3e276ad6d189729e9c1f580cb8289)
- [Clash Verge Rev `78704e92e8b9`](https://github.com/clash-verge-rev/clash-verge-rev/tree/78704e92e8b922e36d1fb937057e77259b5ddb09)
- [Clash Party `7926ddd8bc26`](https://github.com/mihomo-party-org/clash-party/tree/7926ddd8bc26e4a13f8657d607f83909bbf142f0)
- [FlClash `3bd22c49e67c`](https://github.com/concord-net/FlClash/tree/3bd22c49e67c1ae805a6278d102bd317435ad844)
- [LuLu `e6ebfb9a26bd`](https://github.com/objective-see/LuLu/tree/e6ebfb9a26bd7bf64e2eda4eeccbd0d0da871025)
