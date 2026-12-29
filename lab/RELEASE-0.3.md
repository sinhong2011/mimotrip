# MimoTrip 桌面 0.3.0 與 iOS 0.2.1 驗收紀錄

## 真機 Packet Tunnel

**iPhone 13 Pro Max 和 11 吋 iPad Pro 均通過。** 兩台都收到系統確認儲存 VPN 設定的事件，之後每台各啟動四個核心。全部 8 組裝置與核心組合都完成 TCP 1 MiB、UDP 12 KiB 的逐段往返內容核對，共 16 項傳輸檢查。測完後兩台都回報清理成功，已重新安裝並啟動 0.2.1 Build 4。以 devicectl 覆核每台各有一個 MimoTrip 主程序，沒有執行中的 MimoTunnel。

| 裝置 | 核心 | 連線 ms | 閒置 MiB | 峰值 MiB | TCP ms | UDP ms |
|---|---|---:|---:|---:|---:|---:|
| iPhone | Xray-core | 254 | 11.67 | 12.11 | 97.11 | 11.18 |
| iPhone | sing-box | 249 | 12.91 | 14.92 | 168.53 | 20.70 |
| iPhone | mihomo | 166 | 11.77 | 12.77 | 110.05 | 11.30 |
| iPhone | Rust Lite | 162 | 11.61 | 11.95 | 118.73 | 12.51 |
| iPad | Xray-core | 252 | 11.70 | 12.06 | 55.45 | 5.88 |
| iPad | sing-box | 254 | 13.14 | 15.13 | 120.46 | 24.21 |
| iPad | mihomo | 167 | 11.97 | 13.19 | 143.50 | 22.05 |
| iPad | Rust Lite | 171 | 11.59 | 11.91 | 110.36 | 35.37 |

記憶體只計入 Packet Tunnel 擴充程序的實體記憶體，排除 SwiftUI 主程式與裝置內的 VLESS 測試伺服器。連線時間從要求啟動至觀察到 connected，約每 80 ms 檢查一次。閒置在連線後約 670 ms 取樣，峰值取自傳輸完成時的程序讀值。TCP 和 UDP 欄是各自完成整批往返與內容檢查的總耗時。每台每核心只跑一輪，時間差不宜用於判定核心排名。

這是有真實 utun 介面的單一路由測試。僅路由 192.0.2.77/32，沒有設定 DNS，使用裝置內合成 VLESS 節點。結果未涵蓋生產節點、全域接管、DNS 防洩漏、外網速度及長期高負載。兩台裝置均已回復完整版，沒有另外啟動正式 VPN。

原始資料見 iPhone、iPad 和本輪事件。三份資料從 M1 Pro 取回後已核對 SHA-256、逐筆事件順序和流量欄位。可在 iOS 原始碼包根目錄執行下列指令。

```sh
python3 -B ios/tools/tunnel_results.py lab/results/phone-tun.json lab/results/pad-tun.json
python3 -B -m unittest discover -s ios/Tests -p 'test_tunnel*.py'
```

首輪失敗紀錄來自拒絕轉送至本機的舊測試站。修正後只放行當次裝置內回應器的埠。舊版等候逾時紀錄留作故障對照，本輪已通過設定儲存與流量驗證。

本輪真機使用具 saved、connected 和 clean 事件的測試版。其後的測試工具另加入分階段逾時、批次清除舊測試設定，以及確認還原後才發布結果。後續測試版已在 M1 Pro 建置及簽署，未再次安裝到裝置，完整版 IPA 保持不變。

## 桌面

| 環境 | Rust 測試通過 | 程序生命週期 | 10 GiB 用時 | 回環 MiB/s | Xray 取樣峰值 MiB |
|---|---:|---:|---:|---:|---:|
| Windows x64 | 88 | 4/4 | 61.19 s | 167.35 | 30.27 |
| macOS 27.3，M1 Pro | 88 | 5/5 | 4.08 s | 2507.25 | 31.23 |
| Linux x64，WSL | 86 | 4/4 | 1.52 s | 6745.27 | 31.12 |

Rust 總數包括共用引擎 21 項、各平台桌面測試和分開執行的訂閱及 10 GiB 測試。每個平台皆以本機合成資料核對 TCP 內容。程序測試只中止自身啟動的程序，Windows 與 M1 Pro 在主程序遭強制終止後分別經過 13.8 ms 和 1.4 ms 確認埠可重用。這些是單輪觀察值，沒有測量外網速度。

桌面 GUI 開啟 10 秒後、未連線、沒有啟用偵錯工具。M1 Pro 的 RSS 三筆為 96,432、93,792、93,792 KiB，vmmap 實體記憶體為 62.3 M，峰值 69.3 M。Windows 隱藏視窗工作集三筆均為 176 MiB。兩個作業系統的測量口徑不同。M1 Pro 獨立 Rust Lite 核心在本機 TCP 測試前為 4,544 KiB，這不包含桌面或命令列主程式。

### 已驗證的功能與界線

- 三個桌面平台的四個核心均完成 32 MiB TCP 和 31 個 1,024 B UDP 本機回環。訂閱測試支援五種格式，5,000 筆以上超量來源由解析器拒絕，匯入上限仍為 512 筆。
- ARM64 Docker 另在獨立網路命名空間驗證 sing-box 與 mihomo 建立 TUN、SOCKS5 握手、正常退出和還原。未實測主機 TUN 接管、實體外網轉送、DNS 或 IPv6 洩漏、睡眠喚醒和斷電復原。
- 程式與地理規則限定已進入代理或 TUN 的流量。Darwin 27 起，程式規則改選 Xray，若同時指定 TUN 會拒絕啟動。GeoIP 比對已知 IP，GeoSite 比對主機名。
- HTTPS 偵錯工具通過自有測試端點的 TLS、改寫、斷點及暫存憑證清理驗證。只支援單一指定測試站的 HTTP/1.1 GET 和 HEAD。尚未提供完整的內容編輯、WebSocket 逐幀、GraphQL 編輯或自訂腳本。
- macOS 為 Apple Silicon 本機臨時簽署包，通過 codesign 驗證。未完成公證、Intel Mac 與其他 macOS 版本測試。

桌面原始碼包另含 lab/tun/README.md、lab/policy.md、lab/inspect/README.md，可依其中步驟重跑。舊版 App 內回環測試收錄於 ENGINES.md，未合併進真機通道結果。
