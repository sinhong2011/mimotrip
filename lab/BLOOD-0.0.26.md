# Blood 0.0.26 桌面更新

[Blood 官方發行版](https://github.com/anomalyco/blood/releases/tag/v0.0.26)仍屬早期版本。MimoTrip 的桌面 UI 使用 Blood，訂閱與核心規劃走 Rust，iOS 畫面走 SwiftUI。更新沒有改用 Blood 的網路或加密套件。

## 使用方式

- 在「請求檢視 → HAR 摘要」或「目的地主機」的資料列按右鍵，將主機帶入規則草稿。也可選「建立規則」。加入前先核對目的地與動作。右鍵本身不會封鎖流量。
- 節點、規則、即時 HTTPS、HAR 及主機清單可用 Page Up 和 Page Down 翻頁。頁首及頁尾不會循環跳頁。
- [導覽及元件](../desktop/view.blood)使用新版的 [describe_label](https://github.com/anomalyco/blood/blob/v0.0.26/pkg/ui/view.blood#L3428-L3437)，補上模式、開關選取狀態、頁面標題及狀態通知語意。未實測每個平台的螢幕閱讀器。
- 「收至系統匣」只保留一個簡單的場景。首次隱藏時縮減部分緩衝，保留原生視窗、事件輪詢及核心計時器。重新顯示會重畫原頁。場景初始預留量由 512 降為 256，超出後按需成長。

## 建置與回歸

[工具鏈安裝與核對](../docs/BLOOD-TOOLCHAIN.md)提供四個官方發行檔的 SHA-256。使用 `blood pkg update` 重建[鎖檔](../desktop/package.lock)，10 項依賴都指向 `5e39bf1df33b6f948a10ad29dc8060682bf0233d`。在 M1 Pro 的獨立工作目錄執行官方 0.0.25 至 0.0.26 遷移，預覽與套用均為 0 個檔案。新增的互動採手動接入。原生測試使用[模擬視窗](../desktop/interaction_tests.blood)，送入右鍵事件及翻頁按鍵，核對第二頁的主機、確認操作前的規則數量和從系統匣還原的原頁。

| 目標 | 驗證結果 |
|---|---|
| Windows x64 | 2 項 Blood 互動測試。Rust release 23 項引擎、65 項桌面與獨立模擬訂閱測試通過。Clippy 警告視為錯誤。4 項程序生命週期測試通過。 |
| macOS arm64 | M1 Pro、macOS 27.3。2 項 Blood 互動測試。5 項生命週期測試含強制終止與自然停止。發行包通過本機 ad hoc 簽章檢查，未經公證。主程式建置目標 15.0，內附 sing-box 最低為 26.0。未實測舊系統及 Intel。 |
| Linux x64 | WSL Ubuntu 24.04、Mesa lavapipe。2 項 Blood 互動、88 項 Rust 測試及 4 項生命週期測試通過。11 個頁面以軟體 Vulkan 輸出。尚未驗證獨立 Linux 桌面的實體 GPU 和系統匣。 |

## 記憶體及回收

[Windows 對照紀錄](blood-memory.md)顯示 0.0.25 與 0.0.26 未連線首頁的工作集中位數分別為 215.082、216.436 MiB，新版私有工作集 107.838 MiB。兩版各 15 次收起和恢復均成功。沒有量到顯著的 RAM 改善。

在 M1 Pro 執行封裝後的 MimoTrip.app 主程式，使用空白暫存使用者目錄，未啟動核心。暖機 5 秒後每 0.5 秒用 `ps` 取得 RSS，共 20 次，中位數 **93.5 MiB**。緊接著以 `vmmap -summary` 取得當下實體記憶體 **58.3 MiB**、程序峰值 **71.3 MiB**。Windows 工作集、macOS RSS 和實體記憶體的口徑不同。以上均為短時閒置測試。

Mac 的 [mimo-lite 本機回環故障測試](../tools/lifecycle.py)強制終止父程序、代理核心、監督程序後，分別於 1.7、978.1、970.1 ms 釋放埠。Windows 終止父程序與核心後為 15.1、1009.0 ms。這些測試沒有切換整機代理或真實 TUN 路由。
