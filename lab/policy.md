# 桌面程式與地理分流

切換到「規則」模式後，核心會從上往下比對，先命中的規則決定該次連線。全域及直連模式會略過自訂規則。

## 只允許特定程式

Windows 範例只讓指定位置的瀏覽器走代理。請用實際執行檔的完整路徑。

```text
PROCESS-PATH,C:\Program Files\Browser\browser.exe,PROXY
MATCH,REJECT
```

如果只想封鎖一個程式，其他連線照常分流，可以只填 `PROCESS-NAME,example.exe,REJECT`。macOS 請填實際程序名稱或完整執行檔路徑，例如 `/Applications/Browser.app/Contents/MacOS/Browser`。Linux 路徑可用 `/usr/bin/example`。支援含空格的本機路徑，請勿加引號、使用萬用字元或逗號。

程式規則只作用於進入核心的流量。使用本機代理時，忽略代理的程式不受影響。需要攔截更多程式的流量時，可使用桌面 TUN 搭配 mihomo。系統權限、子程序或其他代理轉送，都可能影響核心識別到的程序。無法識別時會繼續比對，因此允許清單應以 `MATCH,REJECT` 結尾。名稱相同的程式都可能命中名稱規則，分流功能無法取代系統防火牆或驗證程式簽章。

### macOS 27 的程式識別限制

在 M1 Pro、macOS 27.3 上，mihomo 1.19.36 能讀取程式規則，但回環實測無法取得用戶端程序，選擇放行或拒絕都落入下一條規則。對於 Darwin 27 以上或核心版本無法判讀的 macOS，MimoTrip 遇到程式規則時會自動選用 Xray-core。手動指定 mihomo 或開啟 TUN 時會中止啟動並提示原因。可關閉 TUN 並切換 Xray，或在不需程式分流時移除這些規則。GeoIP 和 GeoSite 不受此限制影響。

同機 Xray 26.12.22 的名稱及實體路徑都通過放行和拒絕對照。路徑需與系統回報的值完全一致，例如執行檔位於 `/tmp` 時請使用 `/private/tmp` 下的實體路徑。可用 `realpath` 確認。

## 混合分流

```text
# 先攔截廣告類網域，接著讓指定程式走代理
GEOSITE,category-ads-all,REJECT
PROCESS-NAME,example.exe,PROXY
DOMAIN,login.example.test,PROXY
DOMAIN-SUFFIX,example.test,DIRECT
DOMAIN-KEYWORD,telemetry,REJECT
IP-CIDR,192.0.2.0/24,DIRECT
IP-CIDR6,2001:db8::/32,DIRECT
GEOIP,TW,DIRECT
```

- 動作可用 `DIRECT`、`PROXY`、`REJECT`。可在最後一行填 `MATCH,動作` 覆蓋預設處理。省略時，未命中的區網地址與本機網域直連，其餘走代理。
- `GEOIP` 和 CIDR 只比對已有的目的地 IP。Xray 保持 `AsIs`，mihomo 使用 `no-resolve`，避免只為了比對而發起 DNS 查詢。只有網域名稱的連線可用 `GEOSITE` 或網域規則。連線本身、代理節點與使用者啟用的 DNS 服務仍可能需要解析。
- `GEOSITE` 依據資料庫的網域分類，比對清單代碼，也接受例如 `google@cn` 的屬性篩選。可用代碼、屬性和實際命中項目取決於本機資料版本。載入時檢查基礎清單，屬性由核心判讀。
- 每行一條，以半形逗號分隔，空行與開頭為 `#` 的註解行會略過。上限 4096 條及 256 KiB。自訂的程式、Geo 或 `MATCH` 規則需要 mihomo 或 Xray-core。啟用桌面 TUN 時需選擇 mihomo。一般網域與 CIDR 規則沿用原有核心相容性。

## 離線資料

使用隨附的 V2Fly 格式 `cores/geo/geoip.dat` 與 `cores/geo/geosite.dat`。後者由 domain-list-community 的 `dlc.dat` 改名而來。macOS 應用程式套件支援 `Contents/Resources/geo`。可在啟動前將 `MIMOTRIP_GEO_DIR` 設為受信任的本機絕對目錄，以替換內建資料。每個檔案上限 256 MiB。請核對相鄰的授權、來源與 SHA-256 清單，更新後重啟核心。

只複製使用中的資料檔到核心專屬暫存目錄，關閉時隨目錄清除。禁止核心自動更新或下載替代資料。缺檔、檔案結構錯誤或缺少基礎清單會中止啟動。mihomo 的資料驗證還需要使用中的各檔案含有 `CN` 清單。mihomo 的 `GEOIP,LAN` 是內建特例，跨核心使用時可指定隨附資料的 `GEOIP,private`。

## 本機驗證

在工作區根目錄執行，僅使用可信任的同目錄核心與隨附資料。

```powershell
$env:MIMOTRIP_XRAY = (Resolve-Path dist/cores/xray.exe).Path
cargo +1.93.0 test --release --offline --locked --lib policy:: -- --include-ignored --test-threads=1
```

測試包含規則順序、格式、能力、缺檔與清單檢查。兩個核心會分別以 CLI 驗證合成及隨附資料。TCP 測試使用回環位址與臨時連接埠，將本機測試程序的流量送至只接收 VLESS 標頭的測試端。Windows 兩個核心各用四種規則逐一檢查放行和拒絕，合計 16 種情況。macOS 27 對其中四種 mihomo 程式測例驗證啟動前明確拒絕，其餘 12 種透過實際 TCP 驗證。測試端不轉送任何資料，無需真實節點或連網。測試未啟用 TUN，也沒有變更系統代理或 DNS。

| 比對方式 | 測試輸入 |
|---|---|
| `PROCESS-NAME` | 測試程式名稱，SOCKS5 網域 `mimo.invalid` |
| `PROCESS-PATH` | 測試程式的完整路徑，同一網域 |
| `GEOSITE,private` | SOCKS5 網域 `mimo.invalid` |
| `GEOIP,private` | SOCKS5 明確指定 IPv4 `127.0.0.1` |

早期測試將 HTTP CONNECT 請求與測試資料一起寫入，在 mihomo 偶爾無法觀察到放行結果。最終測試改用 SOCKS5，完成交握後才寫入測試資料，並以明確的網域或 IPv4 位址欄位驗證規則。
