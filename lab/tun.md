# MimoTrip 桌面 TUN 測試版

TUN 會建立虛擬網卡，調整系統路由與 DNS，可能中斷其他應用程式的連線。僅供你有權管理的裝置測試。先在一般權限下用本機代理確認節點可用，並儲存工作。遠端連線中或已有其他 VPN 運作時請勿啟用。

## 使用方式

1. 使用隨附且已核對來源的核心。Windows x64 需要已提升的管理員權限，macOS arm64 與 Linux x64 需要 root，Linux 還會檢查 `CAP_NET_ADMIN` 和 `/dev/net/tun`。應用程式不會自行提權。整個程式都會繼承啟動權限，請勿在可由其他人修改的目錄以提升權限執行。
2. 停止本機代理、系統代理與 HTTPS 偵錯，關閉目的地觀察。選取自動、sing-box 或 mihomo。TUN 期間不會執行 Xray 流量統計，可保留原本的統計偏好。使用程式或地理資料分流時，TUN 需要 mihomo。Darwin 27 以上的 macOS 暫不支援以 TUN 配合程式規則，請停用 TUN 並改用 Xray-core。
3. 在「連線總覽」選擇 TUN，核對權限及網絡影響後確認，再啟動代理。此選項只在當次桌面工作階段生效。原有 HTTP 和 SOCKS5 本機埠仍可用。結束時先停止代理，確認網路已復原後再關閉程式。

## 路由、DNS 與限制

- 兩個核心均使用 gVisor、自動路由、嚴格路由及自動偵測出口介面。TUN IPv4 為 `198.18.203.1/30`，IPv6 為 `fd7a:6d69:6d6f:203::1/126`，IPv6 實際啟用取決於平台及核心。啟動會檢查混合埠的程序歸屬及專用 IPv4 可用狀態，無法就緒就停止核心。
- TUN 攔截的 DNS 交由核心處理。上游採用 Cloudflare 1.1.1.1 的 DNS over HTTPS。代理與規則模式透過所選節點查詢。解析節點自身的主機名稱以及直連模式使用獨立直連的加密查詢。啟用代表同意將這些查詢交由該服務處理。沒有配置明文 DNS 備援。
- 核心會讀取可用的網域與協定資訊供分流，保留既有規則順序。個別應用程式自帶的加密 DNS、本機 DNS 服務、區域網路路由、其他 VPN 及平台差異仍可能改變實際結果。請勿假設所有流量一定進入 TUN。
- 沒有安裝常駐斷網保護。啟動失敗會回報錯誤，不會自動降級為普通代理。核心意外退出時，連線可能恢復直連。若網路未恢復，請先停止工作階段，檢查系統的虛擬介面、路由和 DNS，必要時聯絡管理員。
- TUN 僅允許原版 sing-box 1.14.12 和 mihomo 1.19.36。檔案須在應用程式旁或 `cores` 下，也可使用 `MIMOTRIP_SING_BOX`、`MIMOTRIP_MIHOMO` 指定相同檔案的絕對路徑。子程序啟動前會核對內建 SHA-256。兩款 Windows 核心均內嵌 Wintun，無需另行放置 DLL。

## 不啟動網卡的開發驗證

在原始碼工作區指定兩個已驗證核心的絕對路徑，並以 `MIMOTRIP_GEO_DIR` 指向隨附的 `cores/geo`，再執行以下命令。

```sh
cargo test --release --locked --lib desktop_tun::tests -- --include-ignored --nocapture --test-threads=1
```

測試僅執行設定轉換、信任檢查、`sing-box check` 與 `mihomo -t`。若未設定環境變數，對應的外部檢查會略過。Windows 與 Linux 隔離環境已驗證全域、規則、直連及 mihomo 的程序和地理資料分流設定。實體網卡接管、系統 DNS、跨網路切換及異常還原仍需在專用裝置實測。

## 上游說明

- [sing-box TUN](https://github.com/SagerNet/sing-box/blob/v1.14.12/docs/configuration/inbound/tun.md) 與 [路由](https://github.com/SagerNet/sing-box/blob/v1.14.12/docs/configuration/route/index.md)
- [mihomo TUN](https://wiki.metacubex.one/en/config/inbound/tun/) 與 [DNS](https://wiki.metacubex.one/en/config/dns/)
- Windows Wintun 載入程式 [SagerNet](https://github.com/SagerNet/sing-tun/blob/09853d2cb194/internal/wintun/dll_windows.go) 與 [MetaCubeX](https://github.com/MetaCubeX/sing-tun/blob/v0.4.30/internal/wintun/dll_windows.go)
