# 桌面發佈

日常推送與 PR 跑 [CI](../.github/workflows/ci.yml)。在 GitHub Actions 手動執行 [Desktop release](../.github/workflows/release.yml) 會測試三個平台、建置並封裝，最後保留七天供下載檢查。手動執行不會發佈到 Releases。

1. 同步修改 Cargo.toml、Cargo.lock 及 assets/Info.plist 的版本。在 docs/releases/vX.Y.Z.md 寫好該版的說明，下載連結使用固定版本路徑。維護者宜先在 main 執行一次手動建置。
2. 在通過驗證的 main 提交建立帶註解的 vX.Y.Z 標籤，再推送該標籤。工作流程核對標籤、提交、發行說明和版本，在隔離的 GitHub runner 上再次測試及建置。
3. 所有原生安裝包和免安裝包都通過格式、名稱與大小檢查後才建立 SHA256SUMS.txt。只有最後的 publish 工作可以建立 GitHub Release。建立失敗時先檢查 GitHub 的草稿與標籤，避免覆寫已經發佈的版本。

下載按鈕固定連到 GitHub 的 releases/latest/download/檔名。要保留某個版本，改用 releases/download/vX.Y.Z/檔名。單次發佈只含六個桌面下載檔及校驗碼，不會上傳 Xcode 封存、iOS 安裝包、裝置資料或開發設定。

## 建置來源

- Rust 使用 Cargo.lock，Blood 版本及各平台的檔案雜湊固定在 tools/fetch-blood.py。每次都從目前提交編譯桌面應用程式、命令列和獨立 UI。
- tools/pack-minimal.py 的 --runtime 模式核對 v0.3.1 三個封包的固定 SHA-256，取用執行環境與隨附授權。正式桌面建置使用 Rust 1.96.0 執行 `python tools/rust-lite.py cli --output target/rust-lite`，封裝時加入 `--rust-lite-bin target/rust-lite` 替換內建核心、對應原始碼與授權。省略此選項的舊封裝不支援 Rust Lite 連線管理。需要更新這些相依項目時，請同時審核來源、雜湊與授權。其他核心及 Geo 資料維持按需安裝。
- Windows 使用 Inno Setup（6.3+ 或 7）建立目前使用者的安裝程式。macOS 驗證 App 的簽章並建立含 Applications 捷徑的 DMG。這條工作流程沒有 Windows 發行憑證或 Apple 公證金鑰。Linux 以 dpkg-shlibdeps 推導安裝依賴。
- 本機可執行 python3 tools/installer/release.py --tag vX.Y.Z --assets 資料夾 產生下載檔的 SHA-256。該資料夾只可有六個指定檔案及校驗碼。
