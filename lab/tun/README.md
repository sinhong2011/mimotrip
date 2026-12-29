# ARM64 Linux 隔離 TUN 驗收

在有本機 Docker 引擎、`tar`、`/dev/net/tun` 的 ARM64 Linux 測試機，從專案根目錄執行下列命令。建置時需能取得固定摘要的公開映像。此測試無需主機提權。

```sh
sh lab/tun/run.sh
```

腳本為每個核心建立獨立的 `--network none` 容器，僅授予 `NET_ADMIN` 和 TUN 字元裝置讀寫權。無主機目錄掛載、連接埠映射或主機網路共用。啟動前會比對網路命名空間並確認只有 `lo`。結束時銷毀容器及本次建立的映像標籤。

`plans.json` 是桌面 0.3.0 以 `Request::plan` 和 `desktop_tun::configure` 產生的兩份直連設定快照，使用 `Inbound::Mixed(59123)`、模式 2、空規則和無節點。核心版本與設定更新時須同步更新快照與 Docker 映像摘要。測試不讀取訂閱或本機憑證。

在 ARM64 Linux、Docker 28.2.2 實測，sing-box 1.14.12 建立 `tun0`，mihomo 1.19.36 建立 `Meta`。兩者的介面位址皆為 `198.18.203.1`，且 `127.0.0.1:59123` 的 SOCKS5 握手均成功。傳送 SIGTERM 後兩者均正常退出，介面消失、混合埠關閉、容器內 `/proc/net/route` 與 `/etc/resolv.conf` 均和啟動前相同。成功時輸出 `PASS sing-box` 和 `PASS mihomo`。

範圍限於兩個上游核心的虛擬介面生命週期及本機代理入口。未驗證外部資料轉送、真實主機 DNS、所有策略路由表、系統網卡切換、突然斷電或 Windows 與 macOS 驅動程式。桌面應用程式的 Linux 發行檔仍限 x86_64。
