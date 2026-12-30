# 持續整合

[GitHub Actions 工作流程](../.github/workflows/ci.yml)在推送、拉取請求及手動執行時啟動。同一分支或同一拉取請求有更新時，取消尚未完成的舊工作。

## 檢查範圍

| 工作 | 執行內容 |
|---|---|
| Source checks | Ubuntu 先執行儲存庫檢查工具的自我測試，再掃描原始碼和測試桌面封裝。全部通過後才啟動平台測試。 |
| Rust | Ubuntu 24.04、Windows 2025 和 macOS 15 各自使用 Rust 1.93.0，以提交的 `Cargo.lock` 檢查桌面程式、命令列與共享引擎。Clippy 警告視為錯誤。各平台獨立回報結果。 |
| 格式與測試 | Linux 檢查 Rust 格式。三個平台都跑預設測試、文件範例及下方指定的三項本機回環測試。 |
| Blood 桌面 | Apple Silicon 執行器下載並驗證專案指定的 Blood，取得鎖定的套件，執行 `check`、建置桌面版並用模擬視窗測試互動。詳見[工具鏈安裝指南](BLOOD-TOOLCHAIN.md)。 |
| Apple 原始碼 | macOS 檢查三個目標的 plist、entitlements 及 Swift 語法，分開解析外網實驗程式。另在主機編譯並連結 Rust 和五組 Swift 測試。此步驟不會建置 iOS 應用程式、簽署、安裝或操作裝置。 |

工作流程只授予 `contents: read`，關閉 checkout 憑證保留，使用[固定提交的 actions/checkout](https://github.com/actions/checkout/commit/3d3c42e5aac5ba805825da76410c181273ba90b1)。不需要專案密鑰、自架執行器、私有成品、訂閱資料、已下載的代理核心或 iOS 預編譯框架。首次執行需要連線取得公開的工具鏈和套件。

## 在本機重現

從乾淨的儲存庫根目錄執行。準備 Python 3.10 以上、Rustup 和平台編譯工具。Linux 另需 pkg-config 與 OpenSSL 開發標頭，Windows 需 MSVC C++ 建置工具，macOS 需 Xcode。若系統的 Python 3 指令是 `python`，請用它替換 `python3`。

```sh
python3 tools/check-repo.py --self-test
python3 tools/check-repo.py
# macOS
sh ios/tools/test-host.sh
rustup toolchain install 1.93.0 --profile minimal --component rustfmt,clippy --no-self-update
cargo +1.93.0 fmt --all -- --check
cargo +1.93.0 clippy --workspace --all-targets --locked -- -D warnings
cargo +1.93.0 test --workspace --all-targets --locked
cargo +1.93.0 test --workspace --doc --locked
```

以下三項測試只連線到 `127.0.0.1` 上臨時建立的 TCP 監聽埠，涵蓋訂閱失敗訊息遮罩、指定目的地探測及 500 次本機連線。若本機沙箱封鎖回環，請將這組結果與上一組預設測試分開記錄。

```sh
cargo +1.93.0 test -p mimotrip --lib --locked -- --ignored --exact import::tests::mock_subscription_errors_are_local_and_redacted import::tests::probe_only_connects_to_the_selected_local_listener stability::five_hundred_local_probes
```

修改測試名稱時也要同步更新工作流程，確認這組輸出仍為 `3 passed`。請避免改成執行所有略過的測試，其中有些需要額外的執行檔、測試服務或大流量環境。

## 判讀結果

通過代表目前提交在上述範圍內完成檢查。此工作流程不會打包發行版、啟動代理、修改系統網路或連接實機。要確認記憶體、真實 VPN 路由及裝置相容性仍需另外驗證。[工作流程語法與權限說明](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax)可用來核對後續變更。
