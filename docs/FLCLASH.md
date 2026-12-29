# MimoTrip 桌面總覽與 FlClash 功能對照

對照版本為 [concord-net/FlClash 的 3bd22c4](https://github.com/concord-net/FlClash/tree/3bd22c49e67c1ae805a6278d102bd317435ad844)。下表按參考圖的桌面區域排列。FlClash 欄連到該次提交的 Dart 原始碼，MimoTrip 欄連到本庫的實作。範圍只涵蓋桌面版，未逐項實測上游各平台。

## 由上而下看總覽

| 位置 | FlClash | MimoTrip 現況與讀數範圍 |
| --- | --- | --- |
| 左上 | [狀態及啟停][status] | [主卡](../desktop/view.blood)顯示所選節點、模式及本機代理狀態。核心啟動成功後，仍須測試目標網站是否可用。 |
| 右上 | [上下載速率、累計與曲線][traffic] | [流量採樣](../src/traffic.rs)取自 Xray 本機入站，顯示本次累計、速率及峰值。其他核心未有相同讀數，空值以「—」顯示。 |
| 第二行 | [分流模式][modes]、[系統代理與 TUN][takeover] | [總覽控制列](../desktop/view.blood)分開處理規則、全域、直連及系統接管。只啟動本機代理時，應用程式仍要連到該代理埠才會經過它。 |
| 中排左側 | [內網 IP 及 LAN 分享][lan] | 可複製私人 IPv4。[臨時分享](../src/lan_share.rs)須先啟動本機代理及關閉 TUN，手動指定一個來源 IP，有效期 15 分鐘，只支援需驗證的 SOCKS5 TCP CONNECT。帳密驗證沒有加密區域網絡傳輸，只宜在可信網絡使用。 |
| 中排訂閱 | [當前設定、配額及到期日][profile] | [訂閱卡](../src/profile_card.rs)依目前來源的訂閱標頭顯示已用量、總額及剩餘日數。缺少用量資料時會提示未有讀數，切換訂閱時一起切換讀數。 |
| 中排服務 | [服務狀態][services] | 手動觸發[三項 HTTPS 測試](../src/service_status.rs)，經本機代理按當前規則處理。Google 使用 gstatic 的 204 測試，GitHub 和 Claude 首頁使用 HEAD。保留重新導向狀態碼，不跟隨跳轉。 |
| 中排右側 | [記憶體分佈][memory] | [程序記憶體](../src/memory.rs)在 Windows 顯示私人工作集，其他桌面平台顯示 RSS。跨平台比較時要一併註明計量方式。 |
| 左下第一頁 | [即時連線][connections] | 開啟此頁時，[本機連線清單](../src/dashboard_feed.rs)約每兩秒取樣一次，只收集已連到本機代理埠的 TCP 用戶端。每次最多取 100 筆，[總覽](../desktop/dashboard.blood)最多讀取其中 24 筆，列出程式及來源端點。純 TUN 流量不一定會出現。 |
| 左下第二頁 | [近期請求][feeds] | 啟用 Xray 觀察後可見最近接收的目標、協議、來源埠及出口。核心接受請求不代表目標已回應。另有使用者指定範圍的 [HTTPS 偵錯](../src/inspect.rs)或[匯入的 HAR](../src/har.rs)。[請求摘要](../src/dashboard.rs)顯示主機、方法、回應狀態、大小及耗時，不代表整台電腦的瀏覽記錄。 |
| 左下第三頁 | [DNS 查詢及搜尋][dns] | HAR 的 DNS 欄是該請求所記錄的解析耗時。另須主動開啟[本次 Xray 觀察](../src/runtime.rs)，才可看到其內置解析器輸出的部分查詢及快取結果。沒有記錄也不能證明沒有 DNS 洩漏。 |
| 右下 | [各代理群組目前使用的節點][groups] | 可快速前往[分流群組](../src/quick_rules.rs)和[代理節點](../desktop/pages.blood)。群組決定哪些連線走代理、直連或封鎖，走代理的連線共用所選節點。 |

桌面 0.3.5 另提供[手動檢查更新](../desktop/updater.blood)。[更新程式](../src/app_update.rs)讀取 GitHub 最新正式版，下載對應平台的安裝檔並核對大小及 SHA-256，完成後可顯示檔案位置，由使用者決定何時安裝。

## 下一步優先次序

以下是根據原始碼差異提出的驗收條件，尚未全部實現。優先處理「代理運作中，但網站打不開」時最需要的證據。

| 優先次序 | 上游功能 | MimoTrip 缺口及建議驗收方式 |
| --- | --- | --- |
| 1 | [出口 IP、遮罩及品質資訊][ip] | [服務測試](../src/service_status.rs)只驗證三個站點。讓使用者指定測試網域，分開顯示預期分流、實際 HTTPS 結果及查 IP 站看見的出口。預設遮罩 IP，避免用查 IP 站的結果推斷另一個網站的路徑。 |
| 2 | [DNS 上游、分流及備援][rules] | [桌面 TUN](../src/desktop_tun.rs)已有指定解析配置。應可分別設定節點、直連和代理域名的解析器，並在上游逾時時顯示是否採用備援。 |
| 3 | [按群組選擇節點][select] | [引擎分流](../engine/src/routing.rs)將代理規則指向同一出口。驗收時讓兩組域名同時使用不同節點，切換其中一組後，另一組仍使用原節點。 |
| 4 | [按連線識別碼中斷連線][close] | [本機 TCP 快照](../src/dashboard_feed.rs)沒有核心連線識別碼。先由支援的核心提供目的地、命中規則及識別碼，再驗證只中斷選取的一條連線。 |
| 5 | [每份訂閱的自動更新週期][updates] | [訂閱匯入](../src/import.rs)已讀取伺服器建議週期。要能逐份啟停排程、顯示下次更新時間，並在下載失敗時保留現有節點。 |
| 6 | [按程式、域名及節點排名][usage] | [現有採樣](../src/traffic.rs)以本次工作階段為單位。若使用者選擇保留歷史，應可按日期查看各維度的實測流量及清除資料，缺少歸屬的流量獨立列出。 |
| 7 | [本機與 WebDAV 備份還原][backup] | [加密分享](../src/config_share.rs)已有內容預覽及選擇匯入。可沿用同一流程支援 WebDAV，並在兩台裝置都修改過設定時先顯示差異再寫入。 |
| 8 | [編輯總覽][edit]和[排序及停用服務][manage] | [目前卡片排列](../desktop/view.blood)由版面決定。讓使用者隱藏不用的卡片、調整檢查順序並還原預設。停用的服務不應發出測試請求。 |

[status]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/dashboard/widgets/status_card.dart#L47-L81
[traffic]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/dashboard/widgets/traffic.dart#L99-L150
[modes]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/dashboard/widgets/outbound_mode.dart#L48-L82
[takeover]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/dashboard/widgets/network_takeover.dart#L48-L86
[lan]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/dashboard/widgets/intranet_ip.dart#L30-L80
[profile]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/dashboard/widgets/profiles.dart#L21-L84
[services]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/dashboard/widgets/service_status.dart#L25-L84
[memory]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/dashboard/widgets/memory_info.dart#L34-L108
[feeds]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/dashboard/widgets/dashboard_feed.dart#L7-L32
[connections]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/dashboard/widgets/connections_table.dart#L51-L101
[dns]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/connection/requests_dns.dart#L39-L80
[groups]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/dashboard/widgets/proxy_groups.dart#L97-L135
[ip]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/dashboard/widgets/current_outbound_exit.dart#L165-L206
[rules]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/config/dns.dart#L35-L52
[select]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/proxies/card.dart#L12-L30
[close]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/connection/requests_connections.dart#L112-L130
[updates]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/profiles/edit.dart#L160-L184
[usage]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/usage/usage.dart#L22-L30
[backup]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/backup_and_restore.dart#L102-L137
[edit]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/dashboard/dashboard.dart#L68-L141
[manage]: https://github.com/concord-net/FlClash/blob/3bd22c49e67c1ae805a6278d102bd317435ad844/lib/views/dashboard/widgets/service_status_sheet.dart#L78-L137
