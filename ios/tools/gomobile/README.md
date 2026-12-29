# MimoGo

Xray-core、sing-box 和 Mihomo 共用一個 Go runtime。Packet Tunnel 連結同一份靜態程式庫，每次只啟動一個核心。App 的測試版本可透過同一介面使用本機迴環埠。一般版 App 無須連結這個程式庫。

## 從原始碼重建

在 Apple Silicon 的 Mac 上安裝 Go 1.27.2、Xcode 和 Python 3。在專案根目錄執行下列指令。

```sh
bash ios/tools/gomobile/build.sh
```

預設輸出為 `ios/Vendor/MimoGo.xcframework` 和 `ios/Vendor/MimoGo-NOTICES.txt`。可傳入另一個輸出目錄作為第一個參數。腳本使用輸出目錄下的臨時工作區，保留先前版本和中間產物。重複建置時可將 `MIMO_GO_PATH` 及 `MIMO_GO_CACHE` 設為本專案專屬的絕對路徑，避免重複取得套件。Go 模組版本及檢查碼見 `go.mod`、`go.sum`。

產物包含 iOS 17 以上的實機 arm64 和模擬器 arm64 切片。兩者使用相同的 C 標頭。靜態連結使用 Foundation、Security、CoreFoundation、UIKit、Network 和 libresolv。不要同時將另一份 Go 靜態庫連結至同一個可執行檔。

## 介面與測試

- 僅傳入共用引擎按允許清單建立的設定。分享連結和第三方訂閱須先經過解析及轉換。
- `GoEngines.start(_:_:fd:)` 接受 `xray`、`sing-box` 或 `mihomo`。通道的 FD 由 NetworkExtension 擁有，各核心只關閉自己的副本。路由、虛擬網卡位址及 DNS 由宿主設定。
- `fd: -1` 預留給迴環測試。Swift 會檢查唯一入站為 `127.0.0.1` 的 SOCKS 或混合埠。測試設定應拒絕送往所有非迴環目的地的流量。
- `GoEngines.stop()` 會停止當前核心並釋放暫存記憶體。Go 的 25 MiB 記憶體目標只影響垃圾回收。整體使用量需分開測量。

以下測試使用 macOS 主機原生程式庫，無須建立 VPN。同一行程依序啟動三個核心兩輪，各以 SOCKS5 驗證 32 MiB 回傳內容，並測試拒絕重複啟動和停止後關閉本機埠。

```sh
cd ios/tools/gomobile
work="$(mktemp -d)"
export GOPATH="$work/gopath" GOCACHE="$work/gocache" GOWORK=off GOENV=off GOTOOLCHAIN=local
go test -mod=readonly -trimpath -tags with_quic,with_gvisor,with_utls,with_grpc -run '^TestTunnelFormats$' .
go build -mod=readonly -buildmode=c-archive -trimpath -ldflags="-s -w" \
  -tags with_quic,with_gvisor,with_utls,with_grpc -o "$work/libMimoGo.a" .
xcrun --sdk macosx clang -dynamiclib -o "$work/libMimoGo.dylib" \
  -Wl,-force_load,"$work/libMimoGo.a" -framework Security -framework CoreFoundation \
  -framework Foundation -framework Network -framework SystemConfiguration -framework IOKit -lresolv
HOME="$work" python3 -B smoke.py "$work/libMimoGo.dylib"
xcrun --sdk macosx swiftc -swift-version 5 -I include CheckFoundation.swift \
  ../../Tunnel/GoEngines.swift "$work/libMimoGo.a" -framework Security \
  -framework CoreFoundation -framework Foundation -framework Network \
  -framework SystemConfiguration -framework IOKit -lresolv -o "$work/check-foundation"
HOME="$work" "$work/check-foundation"
```

另有兩項檢查。`TestTunnelFormats` 只解析三個核心的通道設定。`CheckFoundation.swift` 使用 Foundation 重新編碼相同的迴環分流規則，核對 Mihomo 啟動結果。Foundation 預設的 `\/32` 使 Mihomo 1.19.36 回傳 -1，使用 `.withoutEscapingSlashes` 保留 `/32` 後可啟動及停止。

這項測試不涵蓋 iOS 的實際通道、節點連通性、裝置切網或背景記憶體限制。授權文字由 `notices.py` 依 iOS 編譯過程實際使用的模組產生。
