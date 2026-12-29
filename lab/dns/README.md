# 本機 DNS 測試伺服器

兩組獨立伺服器只監聽 `127.0.0.1` 的臨時埠。它們直接回答 `.test` 的 A 和 AAAA 查詢，其他名稱一律回覆 `REFUSED`。不遞迴查詢、不調整系統 DNS、代理或憑證庫。回應內的文件範例地址只用來核對結果，測試不會連到這些地址。

| 上游 | A | AAAA | TTL |
|---|---|---|---|
| a | `192.0.2.11` | `2001:db8::11` | 15 秒 |
| b | `198.51.100.22` | `2001:db8::22` | 15 秒 |

## 執行

在專案根目錄建立獨立的 Python 3.11 以上環境。第一次安裝需要套件來源，測試可離線執行。Windows PowerShell 指令如下。

```powershell
python -m venv target/dns-lab
$python = ".\target\dns-lab\Scripts\python.exe"
& $python -m pip install --only-binary=:all: -r lab/dns/requirements.txt
& $python -B lab/dns/lab.py
& $python -B lab/dns/lab.py --xray .\dist\cores\xray.exe
```

macOS 和 Linux 可用 `python3 -m venv target/dns-lab`，之後以 `target/dns-lab/bin/python` 執行相同的 pip 和測試指令。`--xray` 接受受信任的本機執行檔路徑。若未指定，會只跑伺服器與測試客戶端。測試失敗時程式以非零代碼結束。

## 連接其他本機客戶端

執行 `lab/dns/lab.py --serve 120` 讓兩組伺服器在自測成功後繼續執行兩分鐘。單獨使用 `--serve` 可持續 55 分鐘，按 Ctrl+C 可提前結束。最後一行 JSON 提供 `bind`、`cert` 和 `groups`。若同時指定 `--xray`，測試用核心會在自測後退出，只留下 DNS 伺服器。

| JSON 欄位（以 a 組為例） | 使用方式 |
|---|---|
| `groups.a.udp`、`groups.a.tcp` | 兩種傳輸共用相同埠號 |
| `groups.a.dot` | DNS over TLS，兩個位元組的長度前綴 |
| `groups.a.doh` | HTTPS 的 `/dns-query`，支援 HTTP/1.1 POST 和 GET |
| `groups.a.doq` | DNS over QUIC，ALPN 為 `doq`，每條雙向串流一筆查詢，DNS ID 為 0 |
| `cert` | 本次執行的臨時 PEM 公開憑證，SAN 為 `127.0.0.1` |

TLS 客戶端只在該次測試信任這張憑證，並驗證 IP。請保留憑證驗證，不要將它匯入系統信任庫。伺服器載入憑證後立即刪除臨時私鑰檔，正常退出時清除公開憑證。每組的 `Group.log` 只在記憶體中保留最近 256 筆測試區域的傳輸方式、名稱、查詢類型和 EDNS Client Subnet（ECS）。進入 `--serve` 前會清空自測紀錄。

## Windows 實測結果

Python 3.13.1、Xray 26.12.22，使用本目錄指定的相依版本。

| 驗證項目 | 結果 |
|---|---|
| 兩組各測 UDP、TCP、DoT、DoH POST、DoH GET 和 DoQ，每種各測 A + IPv4 ECS、AAAA + IPv6 ECS、A 無 ECS、區域外拒絕 | 48 / 48 通過 |
| Xray 收到 `route.a.test`，只轉給 a 組 UDP，伺服器收到 `192.0.2.0/24` | 通過 |
| Xray 收到 `route.b.test`，只轉給 b 組 TCP，伺服器未收到 ECS | 通過 |
| 獨立客戶端連線至兩組 HTTPS 服務，錯誤路徑回覆 HTTP 400 | 通過 |
| `--serve 2` 逾時退出，臨時憑證已清除 | 通過 |

Xray 測試以標準輸入載入獨立設定，關閉快取和其他上游回退。預設出站拒絕傳輸，僅允許兩組回環上游的指定埠。DoT、DoH、DoQ 由 Python 測試客戶端驗證，未覆蓋 Xray 的加密 DNS、HTTP/2、HTTP/3 或真實網路。
