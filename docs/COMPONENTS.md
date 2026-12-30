# MimoTrip Proxy 桌面版

本版支援 Windows x64、macOS arm64 和 Linux x64。請完整解壓，保留同層的程式、函式庫與授權文件。Windows 開啟 MimoTrip.exe，macOS 開啟 MimoTrip.app，Linux 執行 ./MimoTrip。Windows 發行檔沒有程式碼簽章。macOS 是本機臨時簽署，未經 Apple 公證。

## 第一次使用

1. 已內建 Rust Lite，支援的節點可直接啟動。需要特定核心或功能時，再到「偏好設定 → 下載元件」安裝。
2. 到「訂閱管理」手動填寫節點資料，或貼上自己的節點連結或 HTTPS 訂閱，選取節點後啟動。預設在 127.0.0.1:10818 接受本機 HTTP 和 SOCKS5 連線。只讓信任的程式使用此埠。
3. 在「代理節點」選擇編輯，可改名稱、主機、連接埠、SNI 及認證資料，也能貼上單一新連結，檢查後儲存。密碼欄留空就會保留舊值。訂閱內的修改會另存成獨立本機來源。
4. 如需讓指定網站走代理，在「規則分流」建立群組，將「其餘連線」設為「直連」。Windows 可在「偏好設定 → PAC 與例外」預覽及套用，之後另行開啟系統代理。macOS 及 Linux 可預覽及複製 PAC。
5. 變更預設只在本次工作階段生效。若要下次使用，請手動儲存至「本機保險庫」。

## 下載元件

只在使用者選擇安裝時從 GitHub 取得檔案。元件清單與 SHA-256 固定在 App 內。下載檔和解壓後的檔案都通過校驗才會安裝。請在停止代理和 HTTPS 偵錯後安裝。已安裝的版本可以離線使用。

| 用途 | 元件 | 來源 |
| --- | --- | --- |
| VLESS、REALITY、流量統計 | Xray-core | XTLS/Xray-core |
| TUN、Hysteria2 | sing-box | SagerNet/sing-box |
| TUN、進階分流 | mihomo | MetaCubeX/mihomo |
| 輕量核心 | Rust Lite | 隨桌面版內建的 xray-rust |
| 檢視及改寫自己的測試請求 | HTTPS 檢視工具 | 本專案的 mimo-inspect 元件 |
| IP 地區、網域分類 | GeoIP、GeoSite | v2fly/geoip、v2fly/domain-list-community |

一般 DOMAIN、DOMAIN-SUFFIX 不需安裝地理資料。macOS 版 sing-box 需要 macOS 26 或以上。程式只會啟動選定的核心，安裝元件不會自動開啟 TUN、改動 DNS、變更系統代理或安裝根憑證。

元件依內容雜湊分目錄保存。Windows 位於 `%LOCALAPPDATA%\MimoTrip\components`，macOS 位於 `~/Library/Application Support/MimoTrip/components`，Linux 位於 `$XDG_DATA_HOME/MimoTrip/components` 或 `~/.local/share/MimoTrip/components`。若要釋放已下載元件的空間，完全退出後只移除該 components 目錄，保留上層的保險庫。從完整舊版升級時建議解壓至新的目錄，以免繼續使用舊版隨附的檔案。

## 連線時切換

從「代理節點」或系統匣的「節點」選其他出口。一般代理會透過候選節點請求 `https://www.gstatic.com/generate_204`，檢查時可取消，確認成功才重啟核心。直連且沒有程式規則時只更新所選節點。系統匣的「分流模式」可切換全域、規則、直連。規則模式下也可勾選要啟用的群組。

切換核心會中斷現有連線，失敗時會嘗試恢復原設定。TUN 先交接網卡再由新核心檢查指定出口，期間流量可能直連。此流程尚待實機接管驗證。

## 快速設定分流

在「規則分流」選「新增群組」，填名稱，貼上清單，例如 `example.org, api.test, 192.0.2.0/24`。也可逐行輸入，支援逗號、換行、去重和分頁預覽。要只讓這些網站經代理，選「含子網域」及「代理」，並將「其餘連線」設為「直連」，確認範圍後套用。未命中的連線會使用本機出口。手動規則優先於群組，群組按順序比對。停用單一群組仍保留「其餘連線」設定。選「自動」可還原本機及內網直連、其餘走代理。

Windows 在程式完全退出時，可將只含網域和 IP 的 UTF-8 .txt 檔拖到 MimoTrip.exe 圖示上。程式會以檔名建立群組草稿，選中「含子網域」。按套用前不會更改設定。視窗最小化按鈕左方的圖示會收至系統匣，未套用的草稿會清除。

## 跨裝置共用分流

將清單存為 UTF-8 文字，每行依序為類型、目標、動作，以半形逗號分隔，沒有標題列。上限 128 KiB、4,096 條。可將檔案放在 iCloud Drive、OneDrive 或 WebDAV 同步資料夾，建議由一台裝置維護。雲端服務同步檔案，MimoTrip 需手動匯入。

```text
DOMAIN,api.example.org,PROXY
DOMAIN-SUFFIX,example.org,DIRECT
```

桌面「規則分流」可複製共用規則，再將檔案內容從剪貼簿合併。iPhone 和 iPad 新版原始碼在「規則分流」提供檔案匯入預覽和匯出。合併保留原順序，跳過相同規則，遇到相同條件但動作不同時停止。不會同步刪除或重排。匯出只包含啟用的網域及 IP 規則。群組名稱、停用項目、程式、Geo 與 MATCH 設定留在本機。匯出前請檢查網域和 IP 清單是否涉及隱私。

規則依序比對。未指定最終動作時，本機網域和區網 IP 直連，其餘走代理。自訂規則只控制進入核心的流量。

[專案與建置指南](https://github.com/sinhong2011/mimotrip) · [元件清單與校驗碼](https://github.com/sinhong2011/mimotrip/blob/main/src/components.json) · [安全與復原](https://github.com/sinhong2011/mimotrip/blob/main/SECURITY.md)
