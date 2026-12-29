# 三種客戶端的離線互通測試

同一個合成 VLESS TCP 節點可分別輸出 Xray、sing-box 與 mihomo 的設定。這裡只驗證三種外部核心的共同功能。0.2.0 已加入第四種後端 Rust Lite，四核心切換測試見 [Mimo Engine](../../ENGINES.md) 與 `src/session_tests.rs`。

## 執行

在 Ubuntu x86_64 準備 Python 3、Bubblewrap 與三個已驗證的執行檔。從專案根目錄執行，依序給定 Xray、sing-box、mihomo 的本機路徑。腳本不下載或散布核心。

```sh
sh lab/engines/run.sh /path/to/xray /path/to/sing-box /path/to/mihomo
```

測試使用的上游壓縮檔如下。請先核對下載檔的 SHA-256 再解壓。

| 版本與官方發行頁 | 壓縮檔 | SHA-256 |
| --- | --- | --- |
| [Xray v26.12.22](https://github.com/XTLS/Xray-core/releases/tag/v26.12.22) | Xray-linux-64.zip | `70d9c5eaee8950b117c1a00ee118ae1e65d3bfd4217c7447a4b37b0cb9d7d34e` |
| [sing-box v1.14.12](https://github.com/SagerNet/sing-box/releases/tag/v1.14.12) | sing-box-1.14.12-linux-amd64.tar.gz | `46c37c49897680f296d2af2b142ddc02fce6f9db139ffbf51b61389f6c22be2a` |
| [mihomo v1.19.36](https://github.com/MetaCubeX/mihomo/releases/tag/v1.19.36) | mihomo-linux-amd64-compatible-v1.19.36.gz | `fd5dffb1d8b3a9428fc63b42dc31c7620165cb46a76e0fe313eb1d41ef4d0f69` |

## 驗收條件

1. Bubblewrap 建立獨立網路與 PID 命名空間。只允許回環介面，清空繼承的環境變數，將三個核心複製到同一個暫存記憶體檔案系統。啟動時產生一次性 UUID，設定由標準輸入傳入。
2. 沿用 [sing-box 伺服器與測試函式](../singbox/probe.py)。同一台測試伺服器允許兩個本機目的地。只有經過它才會把指定目的埠改寫到回音服務，避免直接連線造成誤判。
3. 對照組先確認第二個本機目的地確實可以收發資料。接著依序啟動三種客戶端，各自只允許第一個目的地。每次先完成一次真實回傳才視為就緒。
4. SOCKS5 和 HTTP CONNECT 各雙向逐位元組核對 32 KiB 隨機資料。中間嘗試存取第二個目的地，必須確認該端完全沒有收到連線。
5. 伺服器持續運作，每次只有一個客戶端。切換前確認原程序已回收，並實際重新綁定和監聽同一個埠。對照組和三個核心都印出 `PASS` 且結束碼為零才算成功。

## 測量範圍

WSL Ubuntu 24.04 x86_64 上以相同的 `run.sh` 連續執行三輪。每一輪的對照組與三個客戶端都通過，使用的本機混合埠依次為 55267、42593、45303。每輪重新產生測試節點。

| 客戶端 | 第 1 輪 RSS（KiB） | 第 2 輪 RSS（KiB） | 第 3 輪 RSS（KiB） | RSS 中位數（MiB） | 三輪就緒時間（ms） |
| --- | ---: | ---: | ---: | ---: | --- |
| Xray 26.12.22 | 33,108 | 35,400 | 33,712 | 32.92 | 28.6 / 28.2 / 29.3 |
| sing-box 1.14.12 | 57,604 | 56,700 | 61,732 | 56.25 | 104.5 / 80.0 / 80.4 |
| mihomo 1.19.36 | 45,968 | 47,580 | 45,496 | 44.89 | 28.2 / 431.7 / 430.9 |

`ready_ms` 包含啟動、輪詢與首次成功回傳的時間。核心剛開始監聽時若路由尚未就緒，重試的等候也算在內。`client_rss_kib` 是每次驗收結束前的單次 Linux VmRSS 讀值，只算該客戶端程序。這項結果不代表長時間使用或尖峰用量，也不涵蓋 GUI、伺服器、TLS、REALITY、UDP、TUN 或 iOS 封包隧道。
