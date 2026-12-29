# 單一測試端點的 HTTPS 除錯器

只供自己擁有的測試程式和測試伺服器使用。請用合成資料，別輸入帳密、私鑰、權杖或真實使用者內容。`--opt-in` 代表你確認擁有這個端點和客戶端。工具核對指定的主機、連接埠和 TLS 憑證，無法驗證操作者的網域所有權。

## 使用

以下範例假設本機已有 HTTPS 測試伺服器和對應的測試 CA 公開憑證。完整自動測試會自行建立這兩者。

```powershell
dist\tools\mimo-inspect.exe --opt-in --listen-port 18089 --host 127.0.0.1 --target-port 8443 --upstream-ca test-origin-ca.pem --path /demo --rewrite-path /fixture --replace-from BEFORE --replace-to AFTER --limit 20 --output summary.har
```

1. 從第一行 `ready` 讀取 `port` 及暫存的 `ca` 公開憑證路徑。每次啟動都會換一份憑證。
2. 只在測試程式的專用 HTTP 用戶端指定 `127.0.0.1:18089` 作為 CONNECT 代理，並只在這個用戶端的 TLS 環境信任該憑證。保留主機名與憑證驗證。不要安裝到系統，不要變更系統代理。使用憑證釘選的客戶端會拒絕這次連線。
3. 讓該程式向 `https://127.0.0.1:8443/demo` 發出測試 GET。代理會向經 TLS 驗證的指定端點讀取 `/fixture`，將 UTF-8 純文字回應中首次出現的 `BEFORE` 改成 `AFTER`。
4. 從標準輸入送出 `stop` 加換行，或關閉輸入。工具會完成目前的請求、寫入報告，再清除暫存目錄。請等候行程正常結束。強制中止可留下暫存檔或未完成的報告。

## 選項與事件

- `--listen-port` 必填，範圍 1024 至 65535，固定只聽 IPv4 回環。`--host` 預設 `127.0.0.1`，可指定 `localhost` 或單一自有測試網域。`--target-port` 預設 443。外部網域使用預設 TLS 信任，`--upstream-ca` 只允許回環測試端點使用。
- `--path` 是唯一允許顯示和比對的公開測試路徑。比對區分大小寫、忽略查詢字串，其他路徑顯示 `[redacted]`。原有查詢字串會送往原測試主機，不會出現在報告。所有命令列參數均可能對本機行程可見。
- `--rewrite-path` 只改路徑。`--replace-from` 和 `--replace-to` 須成對提供，僅處理 HTTP 200 的 UTF-8 `text/plain`。`--mock-file` 指定單一 UTF-8 純文字檔，符合路徑就直接回應，不連上游，不可同時改寫。三者都要求 `--path`。
- `--breakpoint --path /demo` 會在轉送前送出 `break` 事件。標準輸入接受一行 `resume 1` 或 `abort 1`，數字換成事件中的 `id`。超過 20 秒會中止該請求。除錯器一次處理一個請求。
- 標準輸出為逐行 JSON。`ready` 有 `port,ca`，`break` 有 `id,host,method,path`。`flow` 另外提供 `requestType,responseType,status,ms,bytes,rewritten,connectMs,tlsMs,serverMs`。類型僅顯示允許清單中的 MIME，不含參數。時間為毫秒，總時間含等待斷點，`serverMs` 含上游回應下載。`error` 的 `code` 是 `setup` 或 `dependencies`。
- `--limit` 預設 500，範圍 1 至 2000，達上限自動退出。`--output` 可指定全新的 `.json` 或 `.har`。HAR 只保留主機根網址，時間以單一等候值摘要，不含真實路徑、查詢字串、Cookie、標頭或內容。
- 只處理 HTTP/1.1 GET 和 HEAD，每個 TLS 連線只處理一次。拒絕常見認證標頭、Cookie、請求本文和其他主機。上游只收到工具建立的基本標頭，回應不保留 Cookie、重新導向位置或自訂標頭。回應與文字檔上限各為 512 KiB，不支援壓縮、HTTP/2 或 WebSocket。此工具刻意縮小測試範圍，請勿當作一般瀏覽代理。

## 從原始碼建置及測試

從專案根目錄執行。在隔離虛擬環境安裝套件時才需要套件來源。回環測試使用兩個各自獨立的短期 CA，沒有外部測試請求。套件測試透過 `MIMO_INSPECT_EXE` 指向實際成品，測試執行器本身仍需 Python。

Windows x64 已驗證 Python 3.13。以下 PowerShell 命令使用臨時工作目錄。

```powershell
$work = Join-Path ([IO.Path]::GetTempPath()) ("mimo-inspect-" + [guid]::NewGuid())
python -m venv "$work\venv"
$py = "$work\venv\Scripts\python.exe"
& $py -m pip install --only-binary=:all: -r lab\inspect\requirements.txt pyinstaller==6.22.3
& $py -I -B lab\inspect\test_inspect.py
$env:PYINSTALLER_CONFIG_DIR = "$work\cache"
$oldPath = $env:PATH
try {
    $prefix = & $py -c "import sys;print(sys.base_prefix)"
    $env:PATH = "$prefix;$env:SystemRoot\System32;$env:SystemRoot"
    & $py -I -B -m PyInstaller --onefile --console --noupx --distpath dist\tools --workpath "$work\build" --specpath "$work" tools\mimo-inspect.py
} finally { $env:PATH = $oldPath }
& $py -I -B lab\inspect\notices.py dist\tools
$env:MIMO_INSPECT_EXE = (Resolve-Path dist\tools\mimo-inspect.exe).Path
& $py -I -B lab\inspect\test_inspect.py
```

macOS arm64 已驗證 Python 3.11。測試產物只有本機臨時簽章。

```sh
work=$(mktemp -d)
python3 -m venv "$work/venv"
py="$work/venv/bin/python3"
"$py" -m pip install --only-binary=:all: -r lab/inspect/requirements.txt pyinstaller==6.22.3
PYINSTALLER_CONFIG_DIR="$work/cache" "$py" -I -B -m PyInstaller --onefile --console --noupx --distpath dist/tools --workpath "$work/build" --specpath "$work" tools/mimo-inspect.py
"$py" -I -B lab/inspect/notices.py dist/tools
MIMO_INSPECT_EXE="$PWD/dist/tools/mimo-inspect" "$py" -I -B lab/inspect/test_inspect.py
```

散布時將 `mimo-inspect-NOTICES.txt` 與工具放在一起。主程式需將標準輸入及輸出設為管線，Windows 使用 `CREATE_NO_WINDOW`。保留 `--console` 讓管線可用，首次載入建議預留 15 秒。
