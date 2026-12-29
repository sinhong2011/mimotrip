# MimoTrip Proxy

[下載 0.3.1 桌面測試版](https://github.com/sinhong2011/mimotrip/releases/tag/v0.3.1) · [M1 Pro 實測](lab/mac-cold.md) · [建置](CONTRIBUTING.md) · [安全說明](SECURITY.md)

Windows、macOS、Linux、iPhone 與 iPad 共用一套 Rust 分流引擎。Blood 負責桌面介面，SwiftUI 負責 iOS 介面，Rust 管理設定與核心生命週期。支援自動選擇或手動切換 Xray-core、sing-box、mihomo 和 Rust Lite，每次只啟動一個核心。發行檔不含節點，請先核對發行頁上的 SHA-256 校驗檔。

## 快速開始

[安裝元件與共用分流](docs/COMPONENTS.md) · [iPhone 和 iPad 原始碼與建置](ios/README.md) · [Mimo Engine](ENGINES.md)

桌面 0.3.1 內建 **Rust Lite**，解壓後就能使用相容的節點。需要 Xray-core、sing-box 或 mihomo 時再到「偏好設定 → 下載元件」安裝。只使用一般網域分流時可略過 GeoIP、GeoSite 和 HTTPS 檢視工具。已有合適的本機核心可以直接使用。安裝時會核對下載檔與解壓後的 SHA-256。[固定版本與校驗碼](src/components.json)隨程式發行。升級時請將新版解壓至新目錄。

| 下載 | 壓縮大小 |
| --- | ---: |
| [Windows x64](https://github.com/sinhong2011/mimotrip/releases/download/v0.3.1/MimoTrip-minimal-windows-x64.zip) | 17.46 MB |
| [macOS arm64](https://github.com/sinhong2011/mimotrip/releases/download/v0.3.1/MimoTrip-minimal-mac-arm64.tar.gz) | 15.77 MB |
| [Linux x64](https://github.com/sinhong2011/mimotrip/releases/download/v0.3.1/MimoTrip-minimal-linux-x64.tar.gz) | 19.30 MB |

- 桌面和 iOS 均可手動建立 VLESS、VMess、Trojan、Shadowsocks 及 Hysteria2 節點，預覽後再加入。iOS 左上角可掃描 QR 碼，在清單右滑收藏，左滑編輯或移除本機節點。
- 桌面「代理節點」與 iOS 節點資訊頁提供「編輯節點」。可更新名稱、主機、連接埠、SNI 和認證資料，或用一條分享連結替換。請在停止連線後操作，再手動儲存至保險庫或鑰匙圈。
- 共用規則可放在雲端同步資料夾，桌面「規則分流」使用「複製共用規則」與「貼上合併」，iOS 可直接匯入和匯出 UTF-8 文字檔。合併跳過重複項目，衝突時不覆寫原設定。節點密鑰和訂閱網址不在共用清單內。
- Linux 請安裝中文字型。若使用 C 語系時中文字呈現方框，可在有繁體中文 locale 的系統使用 LANG=zh_TW.UTF-8 ./MimoTrip。

這次 macOS arm64 主程式的最低系統版本為 15.0。按需安裝的 sing-box 需要 macOS 26 或以上。在 15.x 上請選擇其他相容核心。實機建置和測試使用 Apple Silicon。

| 平台 | 開啟方式 | 目前驗證範圍 |
|---|---|---|
| Windows x64 | 完整解壓後執行 `MimoTrip.exe`，請保留同層的 `MimoTrip-ui.exe` | Windows x64 桌面與本機轉發 |
| macOS Apple Silicon | 開啟 `MimoTrip.app` | M1 Pro、macOS 27.3，本機臨時簽署，未公證。主程式建置目標 15.0，未在舊版系統或 Intel Mac 實測 |
| Linux x64 | 解壓並保留執行權限，執行 `./MimoTrip` | Ubuntu / WSL 的本機測試，圖形介面需要相容的顯示環境 |

### 先在桌面驗證本機環境

在包含 `mimo-lite` 的解壓目錄執行。第一個指令只列出選項。第二個使用內建的 Rust Lite，在本機回環位址測試 32 MiB TCP 資料轉發。這兩步不讀取訂閱、不發出外網測試請求，也不修改系統代理。

**Windows PowerShell**

```powershell
.\mimo-lite.exe --help
.\mimo-lite.exe --bench-engine rust-lite
```

**macOS 或 Linux**

```sh
./mimo-lite --help
./mimo-lite --bench-engine rust-lite
```

若只想先跑原始碼測試，安裝 Rust 1.93 以上和平台原生建置工具，在儲存庫根目錄執行 `cargo test --locked --release -p mimo-engine --lib`。不需 Blood、行動裝置、外部代理核心或實際節點。首次執行可能需要取得套件。完整桌面建置與選配元件見[建置指南](CONTRIBUTING.md)。

### 加入自己的節點與訂閱

1. 在你有權使用的服務中，複製**單一節點的分享連結**或**完整 HTTPS 訂閱網址**。請勿貼管理後台網址、管理員密碼或 API 金鑰。分享連結與訂閱網址本身也可能含有密鑰。
2. 桌面開啟「訂閱管理」並按「從剪貼簿匯入」。iPhone 或 iPad 按左上角掃描 QR 碼，或用右上角加號手動填寫、貼上、選相片或開啟文字檔。確認來源再匯入，完成後按需要清除剪貼簿。
3. 在「代理節點」選擇節點，初次測試可先選「全域」及「自動選擇」。桌面按啟動後，預設在 `127.0.0.1:10818` 提供 HTTP 與 SOCKS5。先只在一個測試程式設定這個代理。該埠不設帳密，同機其他程式也能使用。
4. 桌面的「連線診斷」可選擇送出 HTTPS 測試，經目前代理入口請求 `https://www.gstatic.com/generate_204`。收到 HTTP 204 表示這次請求成功。規則模式可能直連該網址。TCP 延遲只反映連至節點的握手時間。
5. 行動版在總覽啟動 VPN，首次需要批准系統設定。這可能中斷其他 VPN。日常版提出 IPv4、IPv6 預設路由，DNS 設為 `1.1.1.1` 與 `1.0.0.1`。停止請在 App 中斷連線。
6. 要保留設定，桌面手動儲存至「本機保險庫」，行動版手動儲存至本機鑰匙圈。後續異動需再次儲存。節點 QR 碼可用 MimoTrip 掃描，顯示前會提示憑證風險，60 秒後或切至背景會隱藏。

桌面按 Esc 回到總覽。**Windows 和 macOS 可從側欄收至系統匣。** 在 Mac 上也可按 ⌘H 或在選單列圖示按右鍵，選「收至選單列」。 視窗程序會完整退出，代理核心與系統匣繼續運作。左鍵點系統匣圖示或再次啟動 MimoTrip 可開回原頁。已套用的設定留在本次工作階段，未送出的輸入、搜尋和確認對話框會清空。收起後仍能使用已解鎖的節點，請勿把它當成鎖定保險庫。

一般最小化仍保留視窗，按主視窗的關閉鍵會退出整個應用程式。Mac 收起時切換成原生選單程序，還原時重建 Blood 視窗。Linux 收起時仍保留介面資源。Windows 與 macOS 左鍵顯示視窗、右鍵開啟選單，Linux 依桌面環境對 StatusNotifier 的支援而定。

## 選核心與省記憶體

| 需求 | 選擇與限制 |
|---|---|
| 自動選擇 | 先考慮可用核心與設定相容性。Hysteria2 優先 sing-box，全域 Shadowsocks 優先 Rust Lite，其他規則模式優先 mihomo，其餘優先 Xray-core。沒有自動測速、換節點或斷線轉直連功能 |
| 指定核心 | 桌面在「偏好設定」或系統匣選擇，行動版先中斷連線後在總覽選擇。手動指定不相容的核心會顯示錯誤 |
| 桌面即時流量或目的地觀察 | 需要 Xray-core。這兩項預設關閉，開啟前請閱讀[本機埠與資料範圍](SECURITY.md) |
| 桌面 TUN | 需要受支援版本的 sing-box 或 mihomo，搭配進階分流時限 mihomo。macOS Darwin 27 起無法搭配程式規則 |
| 不保留視窗 | 用 `mimo-lite` 啟動已儲存的節點，省下桌面介面用量。Rust Lite 是基於 xray-rust 的其中一個核心，可獨立選用 |

桌面切換執行中的核心會中斷現有連線並在原埠重新啟動。若新核心失敗，程式會嘗試還原舊核心。使用系統代理時先還原它。調整節點、模式、統計或連接埠前請先停止代理。

### 命令列常用操作

先在桌面版選取節點，以至少 8 個字元的密碼儲存保險庫，然後退出桌面版。兩個介面共用單一使用者執行鎖，收至系統匣仍會占用。執行下列指令時請按平台加上 `./` 或 `.\` 與 `.exe`。以 Ctrl+C 正常停止。

| 指令 | 用途 |
|---|---|
| `mimo-lite` | 隱藏輸入密碼，依儲存的核心偏好啟動本機代理。無 GUI、系統匣、系統代理代管、TUN 或流量統計 |
| `mimo-lite --engine rust-lite` | 本次指定核心。可選 `auto`、`xray`、`sing-box`、`mihomo`、`rust-lite` |
| `mimo-lite --bench-engine rust-lite` | 以指定核心執行 32 MiB 本機 SOCKS5 TCP 轉發，分列啟動器與核心記憶體 |
| `mimo-lite --bench-udp mihomo` | 測量指定核心的本機 SOCKS5 UDP 往返。兩項核心測試都要指定實際核心 |
| `mimo-lite --check` | 隱藏輸入一條分享連結，由 Xray-core 執行上述外部 HTTPS 204 測試。請勿把連結當作命令列參數 |

### 怎麼看記憶體數字

[M1 Pro 最新實測](lab/mac-cold.md)分開列出首次開啟、收至選單和重新開啟的 RSS。保留原生標題列、Retina 和 Metal。首次開窗時預載固定中文標籤的字形，進入文字編輯後才建立輸入法上下文。UI 仍超過 50 MB，四個核心尚未全部達到前景合計低於 100 MB 的目標。主畫面沿用 MiB，RSS 包含可共用頁面，與 macOS 的 physical footprint 有不同用途。

[Mac 選單列與四核心實測](lab/mac-tray.md)記錄收起時舊 UI 程序退出、核心與連線保留、重開與異常退出的結果。

[Windows 與上一版 M1 Pro 的四核心前景和系統匣實測](lab/foreground-memory.md)使用一條本機 SOCKS5 回音連線。在這台 Windows 測試機上，視窗開啟時整組程序工作集約 65–90 MiB，收起後約 19–44 MiB。Windows 版沿用 Blood 排版、原尺寸和 DirectWrite，預設由 CPU 分區繪製。若大型視窗或高更新率螢幕上較偏好原生 D3D12，可完全退出後在 PowerShell 執行以下指令。變數只需在啟動時設定。

~~~powershell
$env:MIMOTRIP_RENDERER = 'gpu'
Start-Process -FilePath .\MimoTrip.exe
Remove-Item Env:\MIMOTRIP_RENDERER
~~~

[0.3.0 桌面紀錄](lab/RELEASE-0.3.md)中，M1 Pro 開啟介面約 10 秒、未連線時，三次 RSS 介於 93,792 和 96,432 KiB，`vmmap` 回報實體記憶體 62.3 M。該輪 Windows 測試採用舊版隱藏流程。[第一版視窗程序拆分實測](lab/blood-memory.md)保留原版 D3D12 的對照。先前[四核心基準](ENGINES.md)的 M1 Pro Rust Lite 閒置 RSS 中位數 4.44 MiB **只計核心子程序**。Windows 工作集、RSS、Apple 實體記憶體的計量方式不同，直接相加也可能重複計算共享頁面。


## 訂閱與分流

- 支援 VLESS、VMess、Trojan、Shadowsocks、Hysteria2 的部分設定。可從分享連結、逐行清單、Base64、SIP008、Xray JSON、部分 sing-box JSON 和 Clash YAML 內嵌 `proxies` 擷取節點。不執行來源腳本或直接載入整份核心設定。
- 每次匯入最多 2 MiB、512 個節點。桌面保留最多 16 組來源。行動版使用單一清單，非訂閱的本機節點可選擇追加或取代。HTTPS 訂閱不跟隨重新導向，手動更新。來源提供相應標頭時可顯示用量、到期日及建議更新間隔。
- 「全域」讓進入核心的流量走代理，「直連」不使用遠端節點。「規則」由上往下比對，命中第一條後停止。沒有自訂最終動作時，本機網域與區網 IP 直連，其餘走代理。規則最多 4,096 條，桌面 256 KiB、行動版 128 KiB。

以下範例可在桌面與行動版使用。請在規則模式測試。

```text
DOMAIN,api.example.org,PROXY
DOMAIN-SUFFIX,example.org,DIRECT
DOMAIN-KEYWORD,telemetry,REJECT
IP-CIDR,192.0.2.0/24,REJECT
IP-CIDR6,2001:db8::/32,PROXY
```

桌面另支援下列[程式與 Geo 規則](lab/policy.md)。請把程式名稱換成實際執行檔，或用 `PROCESS-PATH` 指定完整實體路徑。`MATCH` 只能放最後。允許清單可用 `MATCH,REJECT` 結尾，避免無法辨識的程式走預設出口。

```text
PROCESS-NAME,example.exe,REJECT
GEOSITE,category-ads-all,REJECT
GEOIP,TW,DIRECT
MATCH,PROXY
```

GeoIP 和 CIDR 只比對已有的目的地 IP，GeoSite 比對網域，不為比對而強制查詢 DNS。桌面進階規則使用 Xray-core 或 mihomo。macOS 27.3 實測 mihomo 1.19.36 無法辨識來源程序，Darwin 27 起的程式規則改用 Xray-core，若指定不相容的核心或 TUN 會拒絕啟動。**分流只控制進入核心的流量**，沒有系統級防火牆或首次連線詢問功能。

## 桌面網路與診斷

桌面使用 [Blood 0.0.26](docs/BLOOD-TOOLCHAIN.md)。節點、規則、主機和請求清單支援 **Page Up / Page Down**。右鍵點選 HAR 摘要或目的地主機列可帶入規則草稿，核對後再按新增。使用「收至系統匣」會保留連線。Windows 和 macOS 重新開啟時會重建視窗並嘗試還原原來的位置和大小。

| 功能 | 使用範圍與注意事項 |
|---|---|
| 系統代理 | 手動啟用。支援 Windows、macOS 目前服務及 Linux GNOME，僅影響遵循設定的應用程式。遇到現有代理、PAC、自動偵測或權限衝突可能拒絕。結束時只嘗試還原仍由 MimoTrip 控制的項目 |
| [TUN 虛擬網卡](lab/tun.md) | 當次工作階段選用，需提升權限，會調整路由並以 Cloudflare DoH 處理攔截的 DNS。不可與系統代理、即時 HTTPS 或 Xray 計量併用。遠端操作或已有 VPN 時請勿啟用。尚未完整驗證實體主機的 DNS、斷電還原與防洩漏 |
| 流量與目的地 | 約每秒取樣，保留 32 筆上下傳和 160 格熱度。目的地觀察另行開啟，最多 128 個主機或 IP，計算代理接受的連線次數。停止後清除，可帶入規則草稿 |
| 路線地圖 | 12 個手動選擇的地區。離線示意，不查詢裝置位置或追蹤實際封包 |
| 請求檢視 | 先移除敏感資料再貼上 HAR。桌面上限 2 MiB、1,024 筆，可依主機、方法和狀態篩選。缺失的數值可能顯示為 0，建立規則後仍需確認 |
| [即時 HTTPS 偵錯](lab/inspect/README.md) | 限自有測試用戶端與單一指定測試站。在測試程式使用 `127.0.0.1:18089` 和本次暫存 CA，請勿將 CA 安裝至系統。僅處理 HTTP/1.1 GET、HEAD，支援斷點、路徑改寫、文字取代及 Map Local |

## 常見問題

- **找不到核心**　請確認已完整解壓，其他核心可在「偏好設定 → 下載元件」安裝。檢查 `cores` 目錄及[核心路徑設定](CONTRIBUTING.md)。只編譯主程式不會自動安裝四個核心。
- **代理已啟動，程式仍然直連**　先核對該程式是否使用本機代理、埠是否一致、目前模式和首條命中規則。若 10818 被占用，可停止代理後改為 1024 至 65535 的其他可用埠。
- **訂閱下載失敗**　確認是 HTTPS 訂閱網址、伺服器憑證有效、沒有重新導向或嵌入帳密。可先用單一分享連結確認格式。
- **退出後網路未恢復**　請按[復原步驟](SECURITY.md)檢查先前的系統代理、路由與 DNS，避免刪除其他程式或管理員設定。

## 進一步閱讀

- [桌面與跨平台功能盤點](lab/FEATURES.md)對照 v2rayN、Clash Verge Rev、FlClash、Clash Party、Karing 和 LuLu。請求檢視和程式分流另參考 Proxyman 與 Little Snitch 的使用情境。

功能範圍以本專案程式碼和[分版測試報告](lab/README.md)為準。第三方核心及資料各有自己的授權與通知，根目錄目前未指定 MimoTrip 自身的授權條款。
