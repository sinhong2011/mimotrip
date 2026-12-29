# Mimo Engine · 核心選擇與實測

桌面 0.3.0 增加 [TUN](lab/tun.md)、[程序及 Geo 規則](lab/policy.md) 和獨立的 [HTTPS 偵錯器](lab/inspect/README.md)。標準代理流程仍使用共享 Rust 引擎。進階規則另外經過 src/policy.rs，限支援的桌面核心。TUN 必須選用 sing-box 或 mihomo。TUN 加進階規則需用 mihomo，無法確認能執行指定程式規則的組合會回報錯誤。iOS 0.2.1 新增通道記憶體讀數，開啟圖表後，前景才會每秒取樣。

[iOS 0.2.1 真機通道測試](lab/RELEASE-0.3.md)已在 iPhone 和 iPad 各完成四個核心的 TCP、UDP 往返驗證，擴充程序峰值介於 11.91 到 15.13 MiB。

下列四核心比較是 0.2.0 基準，完整 App 的用量及通道測試應分開閱讀。

MimoTrip 的桌面版、SwiftUI 主程式和 iOS Packet Tunnel 共用 [mimo-engine](engine/src/lib.rs)。自研範圍包括訂閱解析、節點正規化、規則驗證、相容性篩選、設定生成與測試工具。傳輸協議由四個上游核心實作。桌面每次啟動一個子程序。iOS 擴充每次啟動一個引擎，三個 Go 核心共用一份 Go 執行環境。

## 如何選擇

在桌面偏好設定或系統匣選核心。iOS 在總覽選「代理核心」。預設自動，先檢查是否有對應的執行檔及能否完整轉換必要設定，依序嘗試相容的選項。這項選擇依據節點與功能，沒有在背景逐個測速。啟動後網路異常時不會切換其他節點或改成直連。

| 條件 | 依序偏好 |
|---|---|
| 桌面啟用流量統計或目的地觀察 | 僅 Xray-core |
| Hysteria2 | sing-box、Xray-core、mihomo、Rust Lite |
| 全域 Shadowsocks | Rust Lite、Xray-core、sing-box、mihomo |
| 其他規則模式 | mihomo、Xray-core、sing-box、Rust Lite |
| 其餘 | Xray-core、sing-box、mihomo、Rust Lite |

手動指定時只接受指定的核心。缺少核心、無法保留憑證釘選、自訂 REALITY 參數、傳輸設定或規則時，依相容性回報錯誤。每個核心只支援 [轉換器](engine/src/adapters.rs) 實作的子集。自動優先順序不代表所有組合都支援。只匯入節點，不執行來源提供的任意腳本或接管整份原生設定。

- 桌面在切換前完成規劃。選中相同實際核心時保留原程序。更換核心會中斷既有連線，在原埠重新啟動。若新核心啟動失敗會嘗試還原舊核心，若也失敗會顯示停止。系統代理開啟時先還原它。偏好隨保險庫手動儲存。
- iOS 連線期間鎖定選單。斷開後切換，點「儲存」會寫入本機鑰匙圈。通道啟動時會再次驗證節點和設定。舊版 URI 和新版 JSON 都會通過共享 [C 介面](engine/include)。
- 桌面 `mimo-lite --engine rust-lite` 可無 GUI 啟動。環境變數 MIMOTRIP_XRAY、MIMOTRIP_SING_BOX、MIMOTRIP_MIHOMO、MIMOTRIP_XRAY_RUST 可指定信任的絕對路徑。預設優先找應用程式隨附的版本，再尋找已安裝核心。不要把分享連結當命令列參數。

## 完整 App 未連線時的用量

| 裝置 | 程序實體記憶體用量 | 觀察方式 |
|---|---:|---|
| M1 Pro / macOS 27.3 | 69.3 MiB | 開啟封裝後的 Blood 主視窗，10 秒後量測。RSS 105.42 MiB，vmmap 峰值 76.0 MiB |
| iPhone 13 Pro Max / iOS 27.3.1 | 32.89 MiB | Instruments 啟動 Release build 3，9 秒觀察最後 5 筆的中位數 |
| iPad Pro 11″ 第三代 / iPadOS 27.2.1 | 39.61 MiB | 同上，啟動期間最高取樣 67.14 MiB |

Mac 讀數 與 iOS 讀數 只涵蓋前景主程式。沒有執行 VPN，無法推論 Packet Tunnel 的記憶體上限、背景存活時間或長時高負載用量。

## 四核心實測

每台裝置每個核心重新啟動 3 次，每輪用共享的 [Rust 測試程式](engine/src/bench.rs) 經 SOCKS5 轉發並驗證 32 MiB TCP 回環資料。共 36 次通過。閒置為啟動後等候 650 ms 的取樣。除最高取樣為三輪最大值外，數據均為中位數。啟動計時涵蓋桌面建立子程序並等候就緒，或 iOS 呼叫原生啟動介面，不含開啟 App 的時間。

| 裝置 | 核心 | 閒置 MiB | 最高取樣 MiB | 啟動 ms | 回環 MiB/s |
|---|---|---:|---:|---:|---:|
| M1 Pro | xray | 26.84 | 27.52 | 69.36 | 590.5 |
| M1 Pro | sing-box | 38.03 | 39.36 | 70.17 | 603.3 |
| M1 Pro | mihomo | 32.94 | 33.89 | 71.63 | 661.8 |
| M1 Pro | rust-lite | 4.44 | 5.62 | 14.61 | 596.2 |
| iPhone 13 Pro Max | xray | 20.41 | 20.67 | 16.84 | 940.8 |
| iPhone 13 Pro Max | sing-box | 20.44 | 21.16 | 16.32 | 1087.8 |
| iPhone 13 Pro Max | mihomo | 19.95 | 20.06 | 11.85 | 816.7 |
| iPhone 13 Pro Max | rust-lite | 19.94 | 20.17 | 10.55 | 1052.7 |
| iPad Pro 11″ | xray | 22.36 | 22.61 | 10.91 | 845.8 |
| iPad Pro 11″ | sing-box | 22.30 | 23.22 | 12.54 | 881.2 |
| iPad Pro 11″ | mihomo | 22.13 | 22.39 | 7.03 | 832.3 |
| iPad Pro 11″ | rust-lite | 21.91 | 22.59 | 5.76 | 879.6 |

- Mac 表中為核心子程序 RSS，不含 UI 或啟動器。取樣間隔約 5 ms，可能漏掉短暫峰值。啟動器另外約 5 MiB。RSS 相加可能重複計算共享頁面。
- iPhone 與 iPad 表中為獨立量測 App 整個程序的 phys_footprint，包括 SwiftUI、Rust 和已連結的 Go 執行環境。每次啟動單一後端，透過與擴充相同的 Swift 介面使用本機監聽埠。iOS 表中數據不能直接和 Mac 的核心 RSS 比較，也不能和上方主程式數字相加。
- 本機迴環不含遠端網路、TLS、REALITY 或 TUN 開銷。三輪短測不足以判定 iOS 上哪個核心最省電或長時間最穩定。實機未啟用 VPN，沒有改動現有 VPN 的設定。兩台均已重新安裝並啟動完整簽署版。
- 執行 `python lab/results/report.py` 可核對 M1 Pro、iPhone 和 iPad 原始樣本。桌面用 `mimo-lite --bench-engine` 以及 xray、sing-box、mihomo 或 rust-lite 重跑。iOS 量測入口見 EngineBenchmark.swift。

## 其他驗證及限制

- Windows x64 和 macOS arm64 各通過 21 個共享 Rust 測試、50 個桌面測試及 Blood 導覽測試。包含使用合成 VLESS TCP 節點確認上游收到內容，及 [同埠切換測試](src/session_tests.rs)。後者依序切到 sing-box、mihomo、Rust Lite、Xray-core 及自動，驗證轉發、程序身分、觀察模式下拒絕不相容的切換和埠釋放。未注入新舊核心都無法啟動的雙重故障。
- 另跑 Xray 10 GiB 本機 TCP 測試。Windows 用時 60.99 秒，取樣峰值 27.26 MiB 工作集。M1 Pro 用時 4.12 秒，取樣峰值 31.63 MiB RSS。兩次均逐塊比對，不足以替代長時間穩定性測試。Windows 另通過 [訂閱與更新測試服務](lab/services.py)。
- Linux x64 已用 WSL Ubuntu 24.04 驗證四核心和系統匣程式建置、同埠切換、程序終止及離屏渲染。未驗證實體 Linux GPU 或 GNOME 代理設定。
- ARM64 測試機 用 Docker 隔離網路跑三輪 [sing-box 測試](lab/singbox/README.md)。Xray 透過 VLESS TCP 連 sing-box，驗證 HTTP CONNECT、SOCKS5 和目的地拒絕。沒有對公網開埠，測試後移除臨時容器。
- iOS 的 Swift 與 Rust 介面測試驗證四種 VLESS 通道設定，三種 Go 後端都通過通道格式解析。iPhone 和 iPad 模擬器都通過五種選項的選單測試、規則編輯和工具導覽。完整通道的 TCP/UDP、DNS 與 IPv6 防洩漏、換網和睡眠恢復仍待驗證。此處資料僅對應當時的本機 HTTP/SOCKS5 測試。

## 版本與重建

桌面 0.3.1 可按需安裝 Xray-core 26.12.22、sing-box 1.14.12、mihomo 1.19.36。內建採用 [xray-rust v0.12.0](https://github.com/aimalygin/xray-rust/releases/tag/v0.12.0) 的 Rust Lite。iOS Go 版本鎖在 ios/tools/gomobile/go.mod 和 go.sum，Rust Lite 使用 [Apple SDK](https://github.com/aimalygin/xray-rust-mobile/releases/tag/v0.12.0)。[建置腳本](tools/rust-lite.py) 記錄來源與校驗，Apple 靜態庫中的 Rust 例外處理符號重新命名，避免和共用 Rust 函式庫衝突。

桌面版各元件的來源與雜湊見 [components.json](src/components.json)。macOS 使用 ad hoc 簽署，未經公證。iOS 僅提供原始碼，請使用自己的 Apple 開發團隊簽署。
