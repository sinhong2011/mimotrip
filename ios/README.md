# MimoTrip · iPhone 與 iPad

## 掃碼後用哪個節點？

從 0.3.3 Build 13 起，掃描單一節點後按「加入並選用」，即可在總覽使用它。若已有相同節點，按「選用現有節點」可保留原有名稱及收藏。「只加入」會保留目前選擇。VPN 正在連線或已連線時，新增節點不會改變現有通道，請先中斷再切換。

要確認代理出口，請先在總覽核對節點，暫時選「全域」，按「啟動 VPN」，再到「工具 → 出口診斷」查看結果。若使用「規則」且其他流量設為直連，未命中規則的查 IP 網站會顯示本機出口。「直連」模式不使用所選節點。

## 加密分享設定

0.3.3 Build 12 支援從總覽或節點詳情分享。需要傳多個項目時，請到「工具」選「加密分享設定」，產生後按「分享加密檔案」。AirDrop 和「檔案」都可使用，收件者可在 MimoTrip 內開啟 `.mimoconfig` 檔、解密及選擇要匯入的項目。

0.3.3 Build 11 新增[加密設定 QR](../docs/CONFIG-QR.md)。在「匯入節點」或「工具」可分享，在掃碼、圖片或貼上入口接收。解密後可以逐項選擇。匯入完成後請手動儲存至鑰匙圈。

支援 iOS／iPadOS 17 及以上。實機請先把 `project.yml` 和 `preview.yml` 中的 `MIMO_IDENTIFIER` 改為自己的 Bundle ID，再產生 Xcode 工程。示範識別碼僅供本機開發參考。

## 分流群組及語言

在「分流規則」按「新增規則組」，填入名稱，以逗號或換行分隔網域、IPv4、IPv6 或 CIDR。選擇是否包括子網域，確認去重後的預覽，再指定命中時的處理方式。「其他流量」由所有群組共用。若只希望清單內網站走代理，可選「代理」及「其他流量 → 直連」。停用群組不影響其他流量設定。

可用「規則測試」檢查結果，按右上角勾號後，變更會在下次連線生效。要跨次開啟保留，請儲存至鑰匙圈。匯出檔案會展開已啟用群組，不含群組名稱、已停用項目或其他流量設定。

支援英文、香港繁體中文及一般繁體中文，跟隨系統的 App 語言設定。

## 匯入及分享

在規則群組按分享，確認後顯示 QR 碼或複製文字。首頁掃描、相片及貼上皆可讀取。群組碼以 `mimotrip://rules/v1/` 開頭，使用不含填充字元的 Base64URL 編碼，內容為 UTF-8 JSON。名稱上限 32 個 Unicode 純量，分享碼最長 1,800 位元組。這是可讀取的純文字資料，請留意私人網域。它只包含群組和「其他流量」動作，節點和訂閱需另行分享。匯入會新增群組，可在套用前預覽或取消。儲存後「其他流量」對所有未命中的流量生效。

1. 中斷 MimoTrip VPN 後，從總覽或節點頁的加號開啟[匯入面板](App/ImportView.swift)。可輸入文字、按系統「貼上」、掃描單一 QR 碼、選擇相片或開啟 UTF-8 檔案。相機不可用時可改選相片。若同一張相片辨識出多個不同內容，請先裁切。
2. 支援 VLESS、VMess、Trojan、Shadowsocks 和 Hysteria2 的部分設定，以及逐行清單、Base64、Clash YAML 和 JSON 的節點欄位。每次最多 2 MiB、512 個節點。相機、相片、貼上及檔案中的本機節點直接進入預覽，手動輸入後按「預覽節點」。
3. HTTPS 訂閱只先顯示來源主機。按「下載並預覽」才發出請求，拒絕明文 HTTP、網址中的帳密及重新導向。檢查[預覽](App/NodePreview.swift)中的名稱、主機、連接埠、協定、傳輸與安全層。這些欄位仍可能識別節點，請留意螢幕分享。
4. 首次按「確認匯入」。透過連結或檔案匯入時，僅兩邊都是本機資料且有新增項目、合併不超過 512 筆才可追加。取代會移除目前清單和原訂閱來源，需另行確認。確認時套用已預覽的內容，無須再次下載。若來源、節點內容或順序已改變，請重新預覽。取消不改清單，匯入不會自動連線或儲存。

手上只有伺服器資料時，按加號再選「[手動新增節點](App/ManualNode.swift)」。先選協定，填入主機、連接埠和使用者 ID 或密碼。名稱可留空。視伺服器要求選擇安全層和傳輸方式，使用 VLESS REALITY 時必須提供 SNI 與公鑰。按「預覽」後可按「修改欄位」返回修改。手動新增的單一節點可加入現有訂閱，歸入「本機編輯」，更新相同訂閱時會保留。若要保留至下次開啟，匯入後請按「存入鑰匙圈」。

點選節點或訂閱旁的 QR 圖示，再按「了解風險並顯示」。[節點碼](App/ImportShare.swift)可能是舊 URI 或帶名稱的單一 Xray 出站 JSON，其他 App 未必能讀取。訂閱碼含完整網址，取得者可能下載整份清單。單碼資料上限 2,300 位元組，過大時請改用原始連結。可按「立即隱藏」，60 秒後或 App 離開作用中狀態也會隱藏。請勿截圖或錄影。

## 訂閱、智慧群組與選擇

- [節點頁](App/NodeBrowser.swift)保留一份訂閱或一份本機清單，可搜尋、收藏、篩選協定，按原始順序、名稱或延遲排序。最近使用保留 12 筆選擇。按「更新訂閱」先檢視新增、移除、收藏變動和目前選擇是否失效，再確認更新。若目前節點消失，清單會改選第一筆。伺服器提供對應標頭時顯示剩餘流量、到期日及建議間隔，更新仍須手動執行。
- 在「智慧群組」新增條件。可限制協定，並對名稱、主機或全部欄位（含協定）做不分大小寫的字面比對。例如包含「東京、大阪」並排除「維護」，命中任一包含詞即可，排除優先。群組名稱最多 32 字，包含與排除各最多 12 個關鍵字，每個最多 64 字。最多建立 24 組。
- 先預覽符合數量和前三筆，按「完成」後再按「套用」。[群組](App/SmartGroups.swift)保存篩選條件，清單更新後重新比對，可以保留空群組。更換訂閱來源時保留條件並取消目前分組篩選。改分組不會切換節點、建立備援或自動直連。要保留群組及選取狀態，另按「存入鑰匙圈」。
- VPN 中斷時可對目前篩選出的適用節點做批次 TCP 握手，每次最多四個，單次上限四秒。Hysteria2 等不適用的節點會略過。「選用最低延遲」需要手動點選。TCP 成功無法確認代理認證或 UDP 轉發。

## 手動新增與清單手勢

左上角掃描 QR 碼，右上角加號提供手動新增。選擇協定後填寫伺服器、連接埠、認證和傳輸選項。按預覽後確認，可返回修改。清單右滑收藏或取消收藏，左滑編輯或移除本機節點。正在使用 VPN 或批次測試時會停用編輯和移除。

總覽及節點頁底部可直接儲存尚未保存的變更。「工具」可確認本機鑰匙圈狀態。連線確認頁提供記住目前模式的選項，確認後同一模式換節點也適用。可在「工具 → 連線前確認」重設。iOS 系統授權另行處理。

## 編輯節點

先中斷 MimoTrip VPN 並停止批次測試。長按節點，或點資訊鈕再選「[編輯節點](App/NodeEditor.swift)」。可修改名稱、伺服器、連接埠和適用的 SNI。使用者 ID 或密碼留空會保留原值。更換協定或傳輸方式時，請在「換用分享連結」貼入單一節點連結。

按「預覽」核對新的連線目的地，再按「套用變更」。目前選取、收藏和最近使用記錄會保留。要在下次開啟時保留修改，請另按「存入鑰匙圈」。

訂閱中的修改會標為「本機編輯」。[同一訂閱更新](App/NodeIndex.swift)會保留這些節點，名稱衝突時沿用本機名稱。若連線設定已經不同，來源的原節點會另外出現。合計超過 512 個節點時保留目前清單並取消更新。換用其他來源會移除本機編輯。若只想還原單一節點，可長按移除其本機編輯，再更新訂閱。

## 核心選擇

在總覽的「代理核心」選擇自動、Xray-core、sing-box、mihomo 或 Rust Lite。先斷開 MimoTrip 再換核心。按「儲存」可保留偏好。舊版儲存的 URI 會由同一套 Rust 解析器驗證。舊版沒有核心偏好時，預設自動選擇。

點選節點旁的資訊鈕查看「全域模式可用核心」。這項檢查只在本機產生設定。若本機 VLESS REALITY 使用自訂 `spiderX`，可在符合條件時按「建立相容副本」並確認「新增到清單」。[轉換](Core/Profiles.swift)把副本的 `spiderX` 改為 `/`，重新解析並核對其餘出站欄位，確認 sing-box 與 mihomo 都能產生全域設定後才提供操作。副本另有識別碼和「· 相容」名稱，保留原節點與原選擇。請自行選取副本再連線。訂閱清單、已有相同設定或已達容量上限時不能追加。

SwiftUI 透過 Core/Engine.swift 呼叫共享 Rust 函式庫。主程式負責網路下載、鑰匙圈、UI 及 VPN 授權。Packet Tunnel 以相同的 Rust 規劃器重新建立設定，再由 GoEngines 或 RustLite 啟動選定的傳輸核心。三個 Go 核心共用一個 Go 執行環境。傳輸核心僅連結至通道擴充及獨立測試版本。

## 使用與資料保護

1. 選擇全域、規則或直連。規則依序處理 DOMAIN、DOMAIN-SUFFIX、DOMAIN-KEYWORD、IP-CIDR、IP-CIDR6，最多 4,096 條、128 KiB。可批次加入黑名單（封鎖）或白名單（直連、代理），預覽重複與衝突。試算按 Rust 產生的 Xray 規則順序顯示首條命中，沒有查 DNS 或送出實際流量。「其他流量」預設為自動，本機與內網直連，其餘走代理。也可指定直連、代理或封鎖，該選項適用於所有未命中的流量。按「確認儲存」後，於下次規則模式連線時套用至經過 MimoTrip 的流量。
2. 手動儲存後，清單、訂閱來源、分組、選擇、偏好和規則留在本機鑰匙圈，只限本裝置解鎖時存取。iPhone 和 iPad 各自儲存，不會透過 iCloud 自動同步。日常版不預載節點。從 App 發起連線時，將本次核心、模式、必要節點與規則交給通道。
3. 首次連線需同意系統儲存 VPN 設定。啟動另一條 VPN 可能中斷現有連線。通道提出 IPv4 和 IPv6 預設路由，指定 DNS 為 `1.1.1.1`、`1.0.0.1`。
4. 出口診斷僅在全域或規則模式已連線時手動啟動。它檢查指定的本機路由、HTTPS 204 與 IPv4／IPv6 出口，顯示外部目的地，IP 預設遮罩。規則可能讓測試站直連。結果無法證明所有流量均經過指定節點。
5. 前景計量保留最近 32 次速率和記憶體取樣。地圖起訖地由使用者選擇。請求檢視分析自行提供的 HAR 摘要，上限 8 MiB、10,000 筆，請先移除敏感資料。沒有安裝根憑證或解密 TLS。

## 小工具、即時動態與捷徑

在主畫面或鎖定畫面加入[小工具](Widgets/MimoStatus.swift)。主畫面可選小、中、大三種大小。中型和大型提供節點、匯入及流量捷徑。小工具顯示上次確認的狀態、連線時間、核心及模式。開啟即時流量圖表後也會顯示通道上下傳總計，大型另列取樣速率與下載佔比。

在工具頁開啟「鎖定畫面與動態島」並允許即時動態。支援動態島的機型可長按展開，查看模式、核心、計時、取樣時間、上下傳總計與速率。未取得連續樣本時會隱藏速率。

流量僅在開啟即時圖表且 App 位於前景時取樣。畫面顯示最後一次取樣，背景不會持續測速。系統更新可能延遲，15 分鐘未確認時顯示「待確認」並隱藏流量。獨立的[共用狀態](Core/ConnectionStatus.swift)只保存時間、核心、模式及選用的流量統計，沒有節點、位址或憑證。連線詳情已標記為隱私資料，鎖定時的顯示受系統隱私設定影響。

[捷徑](App/SystemIntegration.swift)提供節點、匯入與流量三個入口，也可自選頁面。外部連結只接受 `mimotrip://home`、`mimotrip://nodes`、`mimotrip://traffic`、`mimotrip://add` 和 `mimotrip://tools`。只會導覽，不會自動讀取剪貼簿、開啟相機、匯入憑證或控制 VPN。

## 建置與簽署

### 準備函式庫

純原始碼版不包含預編譯框架。完整專案需要 arm64 實機和 Apple Silicon 模擬器切片。以下命令從儲存庫根目錄執行，需 Apple Silicon Mac、Xcode、XcodeGen 和 rustup。

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
sh tools/build-engine-ios.sh
```

這會建立 MimoEngine。另兩個傳輸後端只需在缺少或重建時執行。[MimoGo](tools/gomobile/README.md) 要求 Go 1.27.2，[Rust Lite](../tools/rust-lite.py) 需要 Python 3.12 以上、原生工具和 LLVM objcopy。Rust Lite 腳本遇到同名框架或授權檔時會停止。先在獨立目錄建置，避免誤用舊版結果。

```sh
mkdir -p target
stage="$(mktemp -d "$PWD/target/ios-vendor.XXXXXX")"
bash ios/tools/gomobile/build.sh "$stage"
python3 tools/rust-lite.py ios --output "$stage"
printf '%s\n' "$stage"
```

核對後將該目錄的 `MimoGo.xcframework`、`RustLite.xcframework`、`MimoGo-NOTICES.txt`、`RustLite-LICENSE` 和 `RustLite-NOTICE.txt` 放到 `ios/Vendor`，另保留 `Xray-core-LICENSE`。不要複製暫存目錄或另連結舊版 LibXray。只做介面預覽時需要 MimoEngine 和 [preview.yml](preview.yml) 列出的資源，無須兩份傳輸框架。

### 重新產生工程

以 YAML 為準。舊工程可能缺少小工具、新增的來源檔或隱私權清單。新增檔案或更新規格後先執行以下命令。

```sh
cd ios
xcodegen generate --spec preview.yml
xcodegen generate --spec project.yml
cd ..
```

### 三個隨 App 安裝的目標

開啟 `ios/MimoTrip.xcodeproj`，選擇 `MimoTrip` scheme。將三個目標配置到同一開發團隊，每個目標都需與識別碼、權限相符的描述檔。專案預設自動簽署，不附團隊識別碼、開發憑證或私鑰。

| 目標 | 預設 Bundle ID | 需要的權限 |
|---|---|---|
| [MimoTrip](App/MimoTrip.entitlements) | `org.example.mimotrip.proxy` | Network Extensions 的 Packet Tunnel 及 Keychain Sharing |
| [MimoTunnel](Tunnel/MimoTunnel.entitlements) | `org.example.mimotrip.proxy.tunnel` | Network Extensions 的 Packet Tunnel 及 Keychain Sharing |
| [MimoStatus](Widgets/MimoStatus.entitlements) | `org.example.mimotrip.proxy.widget` | Keychain Sharing，沒有 Packet Tunnel 權限 |

三份描述檔都要允許各自的預設鑰匙圈群組和同一個 `$(AppIdentifierPrefix)$(MIMO_IDENTIFIER).status`。三份 Info.plist 的 `MimoStatusGroup` 也要展開成同一值。更改識別碼時統一調整專案的 `MIMO_IDENTIFIER`，保留擴充後綴。確認主程式內嵌 `MimoTunnel.appex` 和 `MimoStatus.appex`。開發簽署的實機版本只適用於描述檔所涵蓋的裝置。

`MimoTripUITests` 是測試目標，無須隨 App 發布。只預覽介面時，開啟 `MimoTripPreview.xcodeproj` 並選擇 `MimoTripPreview` scheme。預覽版與模擬器都不會啟動 VPN。

## 本機測試

在 macOS 儲存庫根目錄執行 `sh ios/tools/test-host.sh`，驗證 Rust 與 Swift 之間的節點匯入、編輯、訂閱更新、分組和規則。App 介面測試請在獨立的模擬器執行 `MimoTripUITests`。這些測試不會啟動實機 VPN。
