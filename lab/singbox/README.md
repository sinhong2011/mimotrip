# Xray 與 sing-box 本機互通測試

這是一次性 VLESS TCP 測試。Python 在同一個網路命名空間內啟動真正的 Xray 用戶端、sing-box 伺服器及 TCP 回音服務。所有連線都經過 `127.0.0.1` 和系統分配的臨時埠。每次執行隨機產生一組 UUID，兩個核心都從標準輸入讀取 JSON。測試不使用訂閱、CA、TUN、系統代理或真實帳號。

## 用 Docker 執行

從專案根目錄執行下列指令。建置時需下載公開映像，執行測試時容器只保留回環介面。腳本在偵測到其他網路介面時會直接結束。

```sh
cd lab/singbox
docker compose build interop
docker compose run --rm --no-deps interop
```

若沒有 Compose，可直接執行以下命令。

```sh
docker build -t mimotrip-interop .
docker run --rm --init --network none --read-only --cap-drop ALL \
  --security-opt no-new-privileges --pids-limit 128 mimotrip-interop
```

Dockerfile 固定 [sing-box v1.14.12](https://github.com/SagerNet/sing-box/releases/tag/v1.14.12)、[Xray-core v26.12.22](https://github.com/XTLS/Xray-core/releases/tag/v26.12.22) 和 Python 3.13 Alpine 的映像摘要。容器無需特權、連接埠映射或掛載主機目錄。此測試映像供本機建置使用。

## 直接使用本機執行檔

需要 Python 3 和已驗證的官方執行檔。請從專案根目錄執行，並將路徑改為各自的實際位置。本機模式只監聽回環位址，與同機使用者共用網路命名空間。多人主機請採用上面的隔離容器。

```sh
python3 lab/singbox/probe.py /path/to/sing-box ./dist/cores/xray
```

```powershell
python lab\singbox\probe.py C:\Tools\sing-box.exe .\dist\cores\xray.exe
```

本次測試用的 sing-box 壓縮檔 SHA-256 可與 [GitHub 發行資訊](https://api.github.com/repos/SagerNet/sing-box/releases/tags/v1.14.12) 的 `assets[].digest` 核對。

| 官方壓縮檔 | SHA-256 |
| --- | --- |
| sing-box-1.14.12-linux-amd64.tar.gz | `46c37c49897680f296d2af2b142ddc02fce6f9db139ffbf51b61389f6c22be2a` |
| sing-box-1.14.12-windows-amd64.zip | `9ac21f14aa2b5e7c9f93109959403fcdbce16932af774e134c34f0ee0da89a47` |

## 判讀結果

成功時程序結束碼為零，並輸出三行 `PASS`。

1. SOCKS5 經 Xray、VLESS、sing-box 抵達本機回音埠，雙向逐位元組核對 32 KiB。
2. HTTP CONNECT 走同一條通道，再次核對獨立的 32 KiB 隨機資料。
3. 使用同一個已授權用戶端嘗試另一個本機測試埠。sing-box 僅允許前面的回音埠，第二個埠必須完全沒有收到連線。

這項測試涵蓋兩個核心的 TCP 互通及目的地限制。TLS、REALITY、UDP、訂閱匯入與實際伺服器的連線品質需要分別驗證。此處未加密的 VLESS 僅供隔離測試，請勿用作公開代理。
