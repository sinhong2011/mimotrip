//! Localize application-owned notices at presentation time. Saved state, logs,
//! network values and the engine protocol retain their original contents.
use crate::language::Language;

pub(crate) fn translate(lang: Language, text: &str) -> String {
    if lang == Language::Hant || text.is_ascii() {
        return text.to_owned();
    }
    // Usage fields are optional and have a different separator from engine events.
    if text.contains("   ·   ") && (text.starts_with("剩餘 ") || text.contains(" 到期（UTC）"))
    {
        return text
            .split("   ·   ")
            .map(|s| render(lang, s, 0))
            .collect::<Vec<_>>()
            .join("   ·   ");
    }
    if let Some((status, engine)) = text.rsplit_once(" · ")
        && matches!(engine, "Xray-core" | "sing-box" | "mihomo" | "Rust Lite")
        && !status.ends_with(' ')
        && status != "核心偏好"
    {
        return format!("{} · {engine}", render(lang, status, 0));
    }
    render(lang, text, 0)
}

fn render(lang: Language, text: &str, depth: u8) -> String {
    if text.is_ascii() || depth > 3 {
        return text.to_owned();
    }
    if let Some((hans, en)) = fixed(text) {
        return lang.pick(text, hans, en).to_owned();
    }
    for &(source, hans, en, fields) in PATTERNS {
        let Some(args) = capture(source, text, fields) else {
            continue;
        };
        let mut output = lang.pick(source, hans, en).split("{}");
        let mut result = String::from(output.next().unwrap_or_default());
        for ((kind, arg), after) in fields.iter().zip(args).zip(output) {
            match kind {
                Label => result.push_str(&render(lang, arg, depth + 1)),
                Number | Literal => result.push_str(arg),
            }
            result.push_str(after);
        }
        return result;
    }
    text.to_owned()
}

enum Field {
    Number,
    Literal,
    Label,
}
use Field::{Label, Literal, Number};

// The copyable history is stricter than the transient status line. Keep only
// app-owned notices, counts and known labels. Never retain arbitrary literal
// values (paths, URLs, pasted text, node names or credentials).
pub(super) fn log_message(text: &str) -> &str {
    fn safe(text: &str, depth: u8) -> bool {
        if depth > 3 {
            return false;
        }
        let engine = |s: &str| mimo_engine::ALL.iter().any(|e| e.label() == s);
        if fixed(text).is_some() || engine(text) || matches!(text, "GeoIP" | "GeoSite") {
            return true;
        }
        if let Some((message, name)) = text.rsplit_once(" · ")
            && engine(name)
            && safe(message, depth + 1)
        {
            return true;
        }
        PATTERNS.iter().any(|&(source, _, _, fields)| {
            capture(source, text, fields).is_some_and(|args| {
                fields.iter().zip(args).all(|(kind, value)| match kind {
                    Number => value.len() <= 10,
                    Label => value.is_empty() || safe(value, depth + 1),
                    Literal => engine(value),
                })
            })
        })
    }
    if text.len() <= 480 && safe(text, 0) {
        text
    } else {
        "已隱藏事件詳細資料"
    }
}

// Match the whole message. Only app-owned labels can be translated recursively.
// Numbers, addresses, filenames and other arguments are always literal.
fn capture<'a>(source: &str, text: &'a str, fields: &[Field]) -> Option<[&'a str; 3]> {
    let mut parts = source.split("{}");
    let mut rest = text.strip_prefix(parts.next()?)?;
    let mut args = [""; 3];
    for (i, kind) in fields.iter().enumerate() {
        let sep = parts.next()?;
        let (value, tail) = if i + 1 == fields.len() {
            (rest.strip_suffix(sep)?, "")
        } else {
            rest.split_once(sep)?
        };
        if matches!(kind, Number)
            && (value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()))
        {
            return None;
        }
        args[i] = value;
        rest = tail;
    }
    Some(args)
}

#[rustfmt::skip]
const PATTERNS: &[(&str, &str, &str, &[Field])] = &[
    ("{} 已安裝並通過 SHA-256 校驗", "{} 已安装并通过 SHA-256 校验", "{} installed and verified with SHA-256", &[Label]),
    ("已匯入 {} 個節點", "已导入 {} 个节点", "Nodes imported: {}", &[Number]),
    ("本機代理已重新啟動。{}", "本地代理已重启。{}", "Local proxy restarted. {}", &[Label]),
    ("HTTPS 測試成功，經本機代理往返 {} ms", "HTTPS 测试成功，经本地代理往返 {} ms", "HTTPS test passed · {} ms round trip via local proxy", &[Number]),
    ("TCP 連線耗時 {} ms", "TCP 连接耗时 {} ms", "TCP connection took {} ms", &[Number]),
    ("請在「下載元件」安裝 {}", "请在「下载组件」安装 {}", "Install {} under Download components.", &[Literal]),
    ("核心偏好 · {}", "核心偏好 · {}", "Preferred engine · {}", &[Label]),
    ("正在啟動 {}…", "正在启动 {}…", "Starting {}…", &[Literal]),
    ("已找到 {} 個核心", "已找到 {} 个核心", "Engines found: {}", &[Number]),
    ("已合併 {} 條共用規則，優先使用原有規則", "已合并 {} 条共享规则，优先使用原有规则", "Shared rules merged: {}. Existing rules take priority.", &[Number]),
    ("已載入 {} 筆請求摘要", "已加载 {} 笔请求摘要", "Request summaries loaded: {}", &[Number]),
    ("可用核心 {}/4  ·  {}", "可用核心 {}/4  ·  {}", "Available engines {}/4  ·  {}", &[Number, Label]),
    ("GitHub 回應 {}，未安裝元件。", "GitHub 回应 {}，未安装组件。", "GitHub returned {}. Component not installed.", &[Literal]),
    ("TUN 位址 {} 已被使用，請檢查其他 VPN。", "TUN 地址 {} 已被使用，请检查其他 VPN。", "TUN address {} is in use. Check other VPNs.", &[Literal]),
    ("剩餘 {} / {}", "剩余 {} / {}", "Remaining {} / {}", &[Literal, Literal]),
    ("{} 到期（UTC）", "{} 到期（UTC）", "Expires {} (UTC)", &[Literal]),
    ("建議每 {} 小時更新", "建议每 {} 小时更新", "Refresh every {} h", &[Number]),
    ("訂閱伺服器回傳 HTTP {}。", "订阅服务器回传 HTTP {}。", "Subscription server returned HTTP {}.", &[Literal]),
    ("規則第 {} 行位於 MATCH 之後，永遠不會生效", "规则第 {} 行位于 MATCH 之后，永远不会生效", "Rule on line {}: rules after MATCH never take effect", &[Number]),
    ("規則第 {} 行{}", "规则第 {} 行{}", "Rule on line {}: {}", &[Number, Label]),
    ("請到「偏好設定 → 下載元件」安裝 {}。", "请到「偏好设置 → 下载组件」安装 {}。", "Install {} under Preferences → Download components.", &[Literal]),
    ("請將 {} 放入 cores/geo 或指定 MIMOTRIP_GEO_DIR", "请将 {} 放入 cores/geo 或指定 MIMOTRIP_GEO_DIR", "Place {} in cores/geo or set MIMOTRIP_GEO_DIR.", &[Literal]),
    ("{} 須為不超過 256 MiB 的一般檔案", "{} 须为不超过 256 MiB 的普通文件", "{} must be a regular file no larger than 256 MiB.", &[Literal]),
    ("無法讀取 {}", "无法读取 {}", "Cannot read {}", &[Literal]),
    ("無法暫存 {}", "无法暂存 {}", "Cannot stage {}", &[Literal]),
    ("{} 複製失敗或內容已變更", "{} 复制失败或内容已变更", "{} could not be copied or changed during copying", &[Literal]),
    ("{} 不是有效的 Geo 資料庫", "{} 不是有效的 Geo 数据库", "{} is not a valid geo database", &[Literal]),
    ("{} 缺少 {} 清單", "{} 缺少 {} 列表", "{} is missing the {} list", &[Literal, Literal]),
    ("清單第 {} 項無效，請輸入網域、IP 或 CIDR。", "列表第 {} 项无效，请输入域名、IP 或 CIDR。", "Invalid item {}. Enter a domain, IP address or CIDR.", &[Number]),
    ("{}   ·   {}   ·   {} 項", "{}   ·   {}   ·   {} 项", "{}   ·   {}   ·   {} items", &[Label, Label, Number]),
    ("清單共 {} 項，已略過重複內容。按「套用群組」才生效。", "列表共 {} 项，已跳过重复内容。按「应用分组」才生效。", "Entries: {}. Duplicates skipped. Select Apply group to save changes.", &[Number]),
    ("已更新 {} 項{}，請到本機保險庫儲存。", "已更新 {} 项{}，请到本地保险库保存。", "Entries updated: {}{}. Save to the local vault.", &[Number, Label]),
    ("其餘連線已設為{}。", "其余连接已设为{}。", "Default route set to {}.", &[Label]),
    ("本機連接埠 {} 已被佔用或無法使用。", "本地端口 {} 已被占用或无法使用。", "Local port {} is busy or unavailable.", &[Number]),
    ("{} 啟動失敗，請檢查節點設定、核心版本與本機連接埠。", "{} 启动失败，请检查节点设置、核心版本与本地端口。", "{} failed to start. Check node settings, engine version and local port.", &[Literal]),
    ("等待 {} 開啟本機連接埠逾時。", "等待 {} 开启本地端口超时。", "Timed out waiting for {} to open the local port.", &[Literal]),
    ("此裝置未安裝 {}，請選擇其他核心", "此设备未安装 {}，请选择其他核心", "{} is not installed. Choose another engine.", &[Literal]),
    ("{} 無法套用此設定，{}", "{} 无法应用此设置，{}", "{} cannot apply these settings. {}", &[Literal, Label]),
    ("匯入第 {} 行與相同條件的動作衝突，請先調整規則。", "导入第 {} 行与相同条件的动作冲突，请先调整规则。", "Line {} conflicts with the action for the same condition. Adjust the rule first.", &[Number]),
];

#[rustfmt::skip]
fn fixed(text: &str) -> Option<(&'static str, &'static str)> {
    Some(match text {
        "使用程式規則前，請先選擇節點。" => ("使用程序规则前，请先选择节点。","Select a node before using app rules."),
        "無法識別完整的程式名稱。請使用本機執行檔名稱。" => ("无法识别完整的程序名。请使用本机可执行文件名。","Enter the complete local executable name."),
        "最多可設定 64 個程式。" => ("最多可设置 64 个程序。","Up to 64 app rules are supported."),
        "程式規則無效。" => ("程序规则无效。","Invalid app rule."),
        "請先移除程式規則，才能使用 Rust Lite。" => ("请先移除程序规则，才能使用 Rust Lite。","Remove app rules to use Rust Lite."),
        "程式規則需要 sing-box、mihomo 或 Xray-core，請先下載相容核心。" => ("程序规则需要 sing-box、mihomo 或 Xray-core，请先下载兼容核心。","Install sing-box, mihomo or Xray-core to use app rules."),
        "Linux 程式規則只支援 sing-box，請安裝後選擇自動或 sing-box。" => ("Linux 程序规则只支持 sing-box，请安装后选择自动或 sing-box。","App rules on Linux need sing-box. Install it and select Auto or sing-box."),
        "Linux 無法同時使用程式與 GeoIP／GeoSite 規則。" => ("Linux 无法同时使用程序与 GeoIP／GeoSite 规则。","Linux cannot combine app rules with GeoIP or GeoSite rules."),
        // lib
        "最多保留 16 組來源，請先移除一組" => ("最多保留 16 组来源，请先移除一组", "Remove a source first. The limit is 16."),
        "TUN 需要 sing-box 或 mihomo，請關閉目的地觀察" => ("TUN 需要 sing-box 或 mihomo，请关闭目的地观察", "TUN needs sing-box or mihomo. Disable destination tracking."),
        "已隱藏事件詳細資料" => ("已隐藏事件详细信息", "Event details hidden"),
        "請先安裝 sing-box 或 mihomo" => ("请先安装 sing-box 或 mihomo", "Install sing-box or mihomo first."),
        "MimoTrip 已啟動" => ("MimoTrip 已启动", "MimoTrip started"),
        "背景工作無法啟動" => ("后台任务无法启动", "Could not start the background task"),
        "已加密儲存到這台裝置" => ("已加密保存到此设备", "Encrypted and saved on this device"),
        "已解鎖本機節點" => ("已解锁本地节点", "Local nodes unlocked"),
        "本機代理已啟動" => ("本地代理已启动", "Local proxy started"),
        "工作已中斷" => ("任务已中断", "Task interrupted"),
        "核心已停止，請檢查節點設定後重試" => ("核心已停止，请检查节点设置后重试", "The engine stopped. Check the node settings and try again."),
        "系統代理輔助程式已中止，請手動檢查並還原系統代理設定。" => ("系统代理辅助程序已中止，请手动检查并还原系统代理设置。", "The proxy helper stopped. Check and restore the system proxy settings manually."),
        "找不到指定核心，請重新檢查" => ("找不到指定核心，请重新检查", "Requested engine not found. Check again."),
        "請先還原系統代理，再重新啟動本機代理。" => ("请先还原系统代理，再重启本地代理。", "Restore the system proxy before restarting the local proxy."),
        "本機代理已停止，請重新套用設定。" => ("本地代理已停止，请重新应用设置。", "Local proxy stopped. Reapply the settings."),
        "無法確認目前核心，請先停止本機代理。" => ("无法确认当前核心，请先停止本地代理。", "Cannot identify the active engine. Stop the local proxy first."),
        "正在套用群組並重新啟動本機代理…" => ("正在应用分组并重启本地代理…", "Applying groups and restarting the local proxy…"),
        "群組未套用，已還原先前的代理設定" => ("分组未应用，已还原先前的代理设置", "Groups not applied. Previous proxy settings restored."),
        "群組未套用，還原失敗，請重新啟動本機代理。" => ("分组未应用，还原失败，请重启本地代理。", "Could not apply groups or restore settings. Restart the local proxy."),
        "正在切換核心，現有連線會中斷…" => ("正在切换核心，现有连接会中断…", "Switching engines will interrupt active connections…"),
        "切換失敗，已還原" => ("切换失败，已还原", "Could not switch engines. Previous settings restored."),
        "切換及還原失敗，代理已停止" => ("切换及还原失败，代理已停止", "Could not switch or restore the engine. Proxy stopped."),
        "TUN 支援 sing-box 和 mihomo。請先關閉 TUN 再使用此核心" => ("TUN 支持 sing-box 和 mihomo。请先关闭 TUN 再使用此核心", "TUN supports sing-box and mihomo. Turn off TUN to use this engine."),
        "請先關閉目的地觀察" => ("请先关闭目的地观察", "Turn off destination tracking first."),
        "請先關閉 TUN，再啟動獨立的 HTTPS 偵錯服務" => ("请先关闭 TUN，再启动独立的 HTTPS 调试服务", "Turn off TUN before starting the HTTPS debugger."),
        "請等待目前的工作完成再試" => ("请等待当前的工作完成再试", "Wait for the current task to finish."),
        "請先停止本機代理再變更設定" => ("请先停止本地代理再变更设置", "Stop the local proxy before changing settings."),
        "請先停止代理和 HTTPS 偵錯再安裝元件。" => ("请先停止代理和 HTTPS 调试再安装组件。", "Stop the proxy and HTTPS debugger before installing components."),
        "未知元件" => ("未知组件", "Unknown component"),
        "正在下載並核對元件…" => ("正在下载并核对组件…", "Downloading and verifying component…"),
        "請先停止系統代理及 HTTPS 偵錯" => ("请先停止系统代理及 HTTPS 调试", "Stop the system proxy and HTTPS debugger first."),
        "請選自動、sing-box 或 mihomo，並關閉目的地觀察" => ("请选自动、sing-box 或 mihomo，并关闭目的地观察", "Choose Automatic, sing-box or mihomo and turn off destination tracking."),
        "已選擇 TUN，啟動代理時生效" => ("已选择 TUN，启动代理时生效", "TUN selected. It will take effect when the proxy starts."),
        "已選擇本機代理" => ("已选择本地代理", "Local proxy selected"),
        "目的地觀察不適用於 TUN" => ("目的地观察不适用于 TUN", "Destination tracking is unavailable in TUN mode."),
        "尚無可更新的訂閱" => ("尚无可更新的订阅", "No subscription to update"),
        "正在讀取訂閱…" => ("正在读取订阅…", "Reading subscription…"),
        "找不到這個節點" => ("找不到这个节点", "Node not found"),
        "已選取節點" => ("已选择节点", "Node selected"),
        "已停止本機代理" => ("已停止本地代理", "Local proxy stopped"),
        "請先到「偏好設定 → 下載元件」安裝一個核心。" => ("请先到「偏好设置 → 下载组件」安装一个核心。", "Install an engine under Preferences → Download components first."),
        "請先選擇節點" => ("请先选择节点", "Select a node first."),
        "Hysteria2 使用 UDP，無法以 TCP 測量延遲" => ("Hysteria2 使用 UDP，无法以 TCP 测量延迟", "Hysteria2 uses UDP. TCP latency testing is unavailable."),
        "正在測試 TCP 延遲…" => ("正在测试 TCP 延迟…", "Testing TCP latency…"),
        "請先匯入節點或建立分流規則" => ("请先导入节点或建立分流规则", "Import nodes or create routing rules first."),
        "已匯入所選設定，請到本機保險庫儲存。" => ("已导入所选配置，请到本地保险库保存。", "Imported selected items. Save them in the local vault to keep them."),
        "請先解鎖已有的本機資料" => ("请先解锁已有的本地数据", "Unlock the existing local data first."),
        "無法儲存節點" => ("无法保存节点", "Could not save nodes"),
        "正在加密…" => ("正在加密…", "Encrypting…"),
        "正在解鎖…" => ("正在解锁…", "Unlocking…"),
        "無法讀取節點" => ("无法读取节点", "Could not read nodes"),
        "本機設定不完整" => ("本地设置不完整", "Incomplete local settings"),
        "請先解鎖" => ("请先解锁", "Unlock first"),
        "已刪除磁碟上的加密副本" => ("已删除磁盘上的加密副本", "Encrypted copy deleted from disk"),
        "請輸入 1024 至 65535 之間的整數" => ("请输入 1024 至 65535 之间的整数", "Enter a whole number from 1024 to 65535."),
        "已套用本機連接埠" => ("已应用本地端口", "Local port updated"),
        "已清除本次使用的節點" => ("已清除本次使用的节点", "Nodes cleared for this session"),
        "未知分流模式" => ("未知分流模式", "Unknown routing mode"),
        "已切換分流模式" => ("已切换分流模式", "Routing mode changed"),
        "規則超過 256 KiB" => ("规则超过 256 KiB", "Rules exceed 256 KiB"),
        "請輸入規則" => ("请输入规则", "Enter a rule."),
        "沒有新的共用規則，已保留原設定" => ("没有新的共享规则，已保留原设置", "No new shared rules. Existing settings kept."),
        "已套用規則分流" => ("已应用规则分流", "Rule-based routing applied"),
        "已清除手動規則，保留群組和其餘連線設定" => ("已清除手动规则，保留分组和其余连接设置", "Manual rules cleared. Groups and fallback settings kept."),
        "TUN 與系統代理不能同時開啟" => ("TUN 与系统代理不能同时开启", "TUN and the system proxy cannot run together."),
        "已還原系統代理" => ("已还原系统代理", "System proxy restored"),
        "請先啟動本機代理" => ("请先启动本地代理", "Start the local proxy first."),
        "已啟用系統代理" => ("已启用系统代理", "System proxy enabled"),
        "找不到來源" => ("找不到来源", "Source not found"),
        "來源名稱限 32 個字元，請勿輸入連結或換行。" => ("来源名称限 32 个字符，请勿输入链接或换行。", "Use up to 32 characters. Leave out links and line breaks."),
        "已更新來源名稱" => ("已更新来源名称", "Source renamed"),
        "已恢復預設來源名稱" => ("已恢复默认来源名称", "Default source name restored"),
        "已切換訂閱來源" => ("已切换订阅来源", "Subscription source changed"),
        "已移除目前來源" => ("已移除当前来源", "Current source removed"),
        "正在測試 HTTPS 連線…" => ("正在测试 HTTPS 连接…", "Testing HTTPS connection…"),
        "無法啟動流量統計，代理仍可使用" => ("无法启动流量统计，代理仍可使用", "Traffic tracking could not start. The proxy is running."),
        "目的地觀察需要選擇自動或 Xray-core" => ("目的地观察需要选择自动或 Xray-core", "Destination tracking requires Automatic or Xray-core."),
        "已啟用流量統計" => ("已启用流量统计", "Traffic statistics enabled."),
        "流量統計已關閉" => ("流量统计已关闭", "Traffic tracking off"),
        "找不到這條規則" => ("找不到这条规则", "Rule not found"),
        "已移除這條規則" => ("已移除这条规则", "Rule removed"),
        "已調整比對順序" => ("已调整匹配顺序", "Matching order updated"),
        "已清除請求摘要" => ("已清除请求摘要", "Request summaries cleared"),
        "下次啟動時將統計目的地主機" => ("下次启动时将统计目的地主机", "Destination tracking will start with the next proxy session."),
        "已關閉目的地統計" => ("已关闭目的地统计", "Destination tracking off"),
        "未知操作" => ("未知操作", "Unknown action"),
        "啟動中" => ("启动中", "Starting"),
        "TUN  ·  sing-box 或 mihomo" => ("TUN  ·  sing-box 或 mihomo", "TUN  ·  sing-box or mihomo"),
        "切換前請還原系統代理" => ("切换前请还原系统代理", "Restore the system proxy before switching."),
        "切換會中斷現有連線" => ("切换会中断现有连接", "Switching interrupts active connections."),
        "目的地觀察需使用 Xray-core" => ("目的地观察需使用 Xray-core", "Destination tracking requires Xray-core."),
        "依節點協定、分流模式和可用核心選擇" => ("依节点协议、分流模式和可用核心选择", "Based on protocol, routing mode and available engines"),
        "待測試" => ("待测试", "Not tested"),
        "輸入內容超過 2 MiB" => ("输入内容超过 2 MiB", "Input exceeds 2 MiB"),
        "請使用 UTF-8 文字" => ("请使用 UTF-8 文字", "Use UTF-8 text."),
        "本機代理位址有誤" => ("本地代理地址有误", "Invalid local proxy address"),
        "HTTPS 測試失敗，請檢查節點、分流規則與網路" => ("HTTPS 测试失败，请检查节点、分流规则与网络", "HTTPS test failed. Check the node, routing rules and network."),
        "連線測試未收到預期的 HTTP 204" => ("连接测试未收到预期的 HTTP 204", "Connection test did not return HTTP 204"),
        // Application updates
        "無法連線至 GitHub，請稍後重試。" => ("无法连接至 GitHub，请稍后重试。", "Cannot reach GitHub. Try again later."),
        "GitHub 暫時限制請求，請稍後再試。" => ("GitHub 暂时限制请求，请稍后再试。", "GitHub rate limit reached. Try again later."),
        "無法核對正式版資料，請稍後重試。" => ("无法核对正式版资料，请稍后重试。", "Cannot verify this release. Try again later."),
        "此平台暫無安裝程式。" => ("此平台暂无安装程序。", "No installer is available for this platform."),
        "安裝檔的大小或 SHA-256 不符，請重新下載。" => ("安装包的大小或 SHA-256 不符，请重新下载。", "Size or SHA-256 mismatch. Download again."),
        "無法儲存安裝檔，請檢查磁碟空間與權限。" => ("无法保存安装包，请检查磁盘空间与权限。", "Cannot save installer. Check disk space and permissions."),
        "無法顯示安裝檔，請重新下載。" => ("无法显示安装包，请重新下载。", "Cannot show the installer. Download again."),
        "更新工作已中斷，請重試。" => ("更新任务已中断，请重试。", "Update interrupted. Try again."),
        // components
        "HTTPS 檢視工具" => ("HTTPS 查看工具", "HTTPS inspector"),
        "無法寫入元件目錄，請檢查磁碟空間與權限。" => ("无法写入组件目录，请检查磁盘空间与权限。", "Cannot write to the components folder. Check disk space and permissions."),
        "元件的大小或 SHA-256 不符，已中止。請重新下載。" => ("组件的大小或 SHA-256 不符，已中止。请重新下载。", "Size or SHA-256 mismatch. Download the component again."),
        "找不到正確的元件檔案。" => ("找不到正确的组件文件。", "The expected component file is missing."),
        "此平台僅支援手動安裝元件。" => ("此平台仅支持手动安装组件。", "Install components manually on this platform."),
        "未知元件。" => ("未知组件。", "Unknown component."),
        "元件需要本機目錄。" => ("组件需要本地目录。", "A local folder is required for components."),
        "元件讀取中斷，請重試。" => ("组件读取中断，请重试。", "Component read interrupted. Try again."),
        "無法替換元件，請停止使用此元件後重試。" => ("无法替换组件，请停止使用此组件后重试。", "Stop using this component and try replacing it again."),
        "無法建立元件下載連線。" => ("无法建立组件下载连接。", "Could not start the component download."),
        "無法連線至 GitHub，請檢查網路再重試。" => ("无法连接至 GitHub，请检查网络再重试。", "Cannot reach GitHub. Check the network and try again."),
        // desktop_proxy
        "已有代理或自動設定，請先在系統設定中確認。" => ("已有代理或自动设置，请先在系统设置中确认。", "An existing proxy or automatic configuration was found. Check your system settings."),
        "無法存取系統代理設定，請檢查權限。" => ("无法访问系统代理设置，请检查权限。", "Cannot access proxy settings. Check permissions."),
        "系統代理未完全還原，請檢查網路設定。" => ("系统代理未完全还原，请检查网络设置。", "System proxy not fully restored. Check network settings."),
        "無效的代理埠。" => ("无效的代理端口。", "Invalid proxy port."),
        "此桌面環境不支援自動設定，請手動指定本機代理。" => ("此桌面环境不支持自动设置，请手动指定本地代理。", "Set the local proxy manually on this desktop."),
        "偵測到外部修改，已保留變更過的設定。" => ("检测到外部修改，已保留变更过的设置。", "External changes detected and preserved."),
        "找不到使用中的網路服務。" => ("找不到正在使用的网络服务。", "No active network service found."),
        "無法確認使用中的網路服務。" => ("无法确认正在使用的网络服务。", "Cannot identify the active network service."),
        // desktop_tun
        "TUN 需要由本機產生的回環代理設定。" => ("TUN 需要由本地生成的回环代理设置。", "TUN requires a locally generated loopback proxy configuration."),
        "TUN 已加入此設定。" => ("TUN 已加入此设置。", "TUN is already configured."),
        "桌面 TUN 僅支援 sing-box 或 mihomo。" => ("桌面 TUN 仅支持 sing-box 或 mihomo。", "Desktop TUN supports only sing-box and mihomo."),
        "無法確認 TUN 位址是否可用。" => ("无法确认 TUN 地址是否可用。", "Cannot check whether the TUN address is available."),
        "TUN 需要系統管理員權限，程式不會自動提升權限。" => ("TUN 需要系统管理员权限，程序不会自动提升权限。", "TUN requires administrator privileges. MimoTrip will not request elevation automatically."),
        "桌面 TUN 需要 root 權限，程式不會自動提升權限。" => ("桌面 TUN 需要 root 权限，程序不会自动提升权限。", "Desktop TUN requires root. MimoTrip will not request elevation automatically."),
        "Linux TUN 需要 CAP_NET_ADMIN 和 /dev/net/tun 裝置。" => ("Linux TUN 需要 CAP_NET_ADMIN 和 /dev/net/tun 设备。", "Linux TUN requires CAP_NET_ADMIN and /dev/net/tun."),
        "TUN 介面未就緒，已中止啟動。請檢查權限、虛擬網卡驅動及其他 VPN。" => ("TUN 接口未就绪，已中止启动。请检查权限、虚拟网卡驱动及其他 VPN。", "TUN interface unavailable. Check permissions, virtual adapter drivers and other VPNs."),
        "TUN 僅接受隨附核心或指定絕對路徑，禁止從 PATH 啟動。" => ("TUN 仅接受随附核心或指定绝对路径，禁止从 PATH 启动。", "Use a bundled engine or an absolute path for TUN. PATH lookup is disabled."),
        "目前未提供這個平台的已驗證 TUN 核心。" => ("当前未提供这个平台的已验证 TUN 核心。", "No verified TUN engine is available on this platform."),
        "無法驗證 TUN 核心。" => ("无法验证 TUN 核心。", "Cannot verify the TUN engine."),
        "TUN 核心 SHA-256 不符，請使用隨附的原版核心。" => ("TUN 核心 SHA-256 不符，请使用随附的原版核心。", "TUN engine SHA-256 mismatch. Use the original bundled engine."),
        // engine_runtime
        "無法解析核心路徑。" => ("无法解析核心路径。", "Cannot resolve the engine path."),
        "無法建立核心暫存目錄。" => ("无法建立核心临时目录。", "Cannot create the engine's temporary folder."),
        // har
        "HAR 超過 2 MiB，請縮小匯出範圍。" => ("HAR 超过 2 MiB，请缩小导出范围。", "HAR exceeds 2 MiB. Export a smaller selection."),
        "請提供含有 log.entries 的有效 HAR，最多 1,024 筆。" => ("请提供含有 log.entries 的有效 HAR，最多 1,024 笔。", "Provide a valid HAR with up to 1,024 log.entries."),
        "這份 HAR 沒有可顯示的 HTTP 或 WebSocket 請求。" => ("这份 HAR 没有可显示的 HTTP 或 WebSocket 请求。", "No HTTP or WebSocket requests to show in this HAR."),
        "HAR 請求陣列" => ("HAR 请求数组", "HAR request array"),
        "HAR 超過 1,024 筆" => ("HAR 超过 1,024 笔", "HAR exceeds 1,024 entries"),
        // import
        "訂閱內容超過 2 MiB。" => ("订阅内容超过 2 MiB。", "Subscription exceeds 2 MiB."),
        "請使用完整的 HTTPS 訂閱網址，網址中不可包含帳號或密碼。" => ("请使用完整的 HTTPS 订阅网址，网址中不可包含账号或密码。", "Use a full HTTPS subscription URL without a username or password."),
        "為保護訂閱金鑰，請使用 HTTPS 或直接貼上節點內容。" => ("为保护订阅密钥，请使用 HTTPS 或直接粘贴节点内容。", "Use HTTPS or paste node data directly to protect your subscription key."),
        "訂閱網址過長。" => ("订阅网址过长。", "Subscription URL is too long."),
        "無法建立 HTTPS 用戶端。" => ("无法建立 HTTPS 客户端。", "Cannot create the HTTPS client."),
        "訂閱下載逾時，請稍後重試。" => ("订阅下载超时，请稍后重试。", "Subscription download timed out. Try again later."),
        "無法下載訂閱，請檢查網路、網址與 HTTPS 憑證。" => ("无法下载订阅，请检查网络、网址与 HTTPS 证书。", "Download failed. Check your connection, URL and HTTPS certificate."),
        "訂閱網址要求重新導向，請直接貼上最終的 HTTPS 網址。" => ("订阅网址要求重定向，请直接粘贴最终的 HTTPS 网址。", "Subscription redirects are blocked. Paste the final HTTPS URL."),
        "讀取訂閱失敗或逾時。" => ("读取订阅失败或超时。", "Cannot read the subscription or the request timed out."),
        "訂閱下載逾時。" => ("订阅下载超时。", "Subscription download timed out."),
        "訂閱內容並非有效的 UTF-8 文字。" => ("订阅内容并非有效的 UTF-8 文字。", "Subscription is not valid UTF-8."),
        "節點位址或連接埠無效。" => ("节点地址或端口无效。", "Invalid node address or port."),
        "無法解析節點位址。" => ("无法解析节点地址。", "Cannot resolve the node address."),
        "節點未接受 TCP 連線或連線逾時。" => ("节点未接受 TCP 连接或连接超时。", "TCP connection refused or timed out."),
        // inspect
        "找不到應用程式目錄" => ("找不到应用目录", "Application folder not found"),
        "請到「偏好設定 → 下載元件」安裝 HTTPS 檢視工具。" => ("请到「偏好设置 → 下载组件」安装 HTTPS 查看工具。", "Install the HTTPS inspector under Preferences → Download components."),
        "請檢查偵錯設定，欄位不可換行" => ("请检查调试设置，字段不可换行", "Check debugger settings. Fields must be single-line."),
        "請指定測試用 HTTPS 網址，不含帳號、查詢參數或片段" => ("请指定测试用 HTTPS 网址，不含账号、查询参数或片段", "Use an HTTPS test URL without credentials, query parameters or fragments."),
        "測試站與偵錯代理不可使用同一個本機埠" => ("测试站与调试代理不可使用同一个本地端口", "The test site and debugger must use different local ports."),
        "請填寫新路徑、要取代的文字，或本機回應檔的完整路徑" => ("请填写新路径、要取代的文字，或本地响应文件的完整路径", "Enter a new path, replacement text or the full path of a local response file."),
        "已有偵錯工作階段" => ("已有调试会话", "A debugging session is already active"),
        "無法啟動本機 HTTPS 偵錯工具" => ("无法启动本地 HTTPS 调试工具", "Could not start the local HTTPS debugger"),
        "無法接收偵錯事件" => ("无法接收调试事件", "Cannot receive debugging events"),
        "建立本次測試憑證中…" => ("建立本次测试证书中…", "Creating a test certificate…"),
        "正在啟動本機偵錯…" => ("正在启动本地调试…", "Starting local debugging…"),
        "已停止，臨時憑證不再使用" => ("已停止，临时证书不再使用", "Stopped. Temporary certificate retired."),
        "已停止 HTTPS 偵錯" => ("已停止 HTTPS 调试", "HTTPS debugging stopped"),
        "沒有等待中的請求" => ("没有等待中的请求", "No pending requests"),
        "偵錯未啟動" => ("调试未启动", "Debugger is not running"),
        "斷點已失效" => ("断点已失效", "Breakpoint expired"),
        "已放行請求" => ("已放行请求", "Request allowed"),
        "已中止請求" => ("已中止请求", "Request canceled"),
        "已清除本次請求摘要" => ("已清除本次请求摘要", "Session request summaries cleared"),
        "未知偵錯指令" => ("未知调试指令", "Unknown debugger command"),
        "127.0.0.1:18089  ·  等待測試用戶端" => ("127.0.0.1:18089  ·  等待测试客户端", "127.0.0.1:18089  ·  Waiting for a test client"),
        "127.0.0.1:18089  ·  正在擷取" => ("127.0.0.1:18089  ·  正在捕获", "127.0.0.1:18089  ·  Capturing"),
        "無法啟動，請檢查路徑、埠及工具相依套件" => ("无法启动，请检查路径、端口及工具依赖包", "Startup failed. Check the path, port and dependencies."),
        "服務已結束，請檢查網址、埠和工具相依套件" => ("服务已结束，请检查网址、端口和工具依赖包", "Service ended. Check the URL, port and dependencies."),
        "啟動逾時，偵錯服務已停止" => ("启动超时，调试服务已停止", "Startup timed out. Debugger stopped."),
        "已改寫" => ("已改写", "Rewritten"),
        "原始" => ("原始", "Original"),
        // lease
        "無法與系統代理輔助程式通訊，請檢查系統代理設定。" => ("无法与系统代理辅助程序通信，请检查系统代理设置。", "Cannot reach the proxy helper. Check the system proxy settings."),
        "無效的本機代理埠。" => ("无效的本地代理端口。", "Invalid local proxy port."),
        "無法啟動系統代理輔助程式，請檢查 mimo-lite。" => ("无法启动系统代理辅助程序，请检查 mimo-lite。", "Cannot start the proxy helper. Check mimo-lite."),
        // macos_tray
        "請重新解壓縮完整的 MimoTrip.app。" => ("请重新解压缩完整的 MimoTrip.app。", "Extract the entire MimoTrip.app bundle again."),
        "無法重新開啟視窗，已保留代理連線。" => ("无法重新开启窗口，已保留代理连接。", "Could not reopen the window. Proxy connections are still active."),
        "無法啟動選單或視窗，請檢查 MimoTrip.app 套件是否完整。" => ("无法启动菜单或窗口，请检查 MimoTrip.app 套件是否完整。", "Could not launch the menu or window. Check the MimoTrip.app bundle."),
        "選單無法保持執行。已安全停止本機代理。" => ("菜单无法保持运行。已安全停止本地代理。", "The menu could not stay open. The local proxy stopped safely."),
        "視窗意外關閉，可從選單列重新開啟。" => ("窗口意外关闭，可从菜单列重新开启。", "Window closed unexpectedly. Reopen it from the menu bar."),
        // node_editor
        "節點清單已變更，請重新開啟編輯" => ("节点列表已变更，请重新开启编辑", "Node list changed. Reopen the editor."),
        "節點欄位過長或含有控制字元，請改用匯入" => ("节点字段过长或含有控制字符，请改用导入", "Fields are too long or contain control characters. Use Import."),
        "每個欄位限輸入一行文字" => ("每个字段限输入一行文字", "Use one line per field."),
        "請確認節點資料，尚未加入清單" => ("请确认节点数据，尚未加入列表", "Check node details. The node was not added."),
        "請先預覽節點" => ("请先预览节点", "Preview the node first."),
        "已建立本機來源，原訂閱保留在「訂閱管理」" => ("已建立本地来源，原订阅保留在「订阅管理」", "Local source created. The original remains under Subscriptions."),
        "此來源已達 512 個節點，無法加入新節點" => ("此来源已达 512 个节点，无法加入新节点", "This source has reached the 512-node limit."),
        "已加入節點，若要長期保留請另存至本機保險庫" => ("已加入节点，若要长期保留请另存至本地保险库", "Node added. Save to the local vault to keep it."),
        "已載入新連結，確認欄位後再儲存" => ("已加载新链接，确认字段后再保存", "New link loaded. Review the fields before saving."),
        "請使用單行欄位，勿貼上多行文字" => ("请使用单行字段，勿粘贴多行文字", "Use single-line fields. Do not paste multiple lines."),
        "連接埠應為 1 至 65535 的整數" => ("端口应为 1 至 65535 的整数", "Enter a port from 1 to 65535."),
        "已切換到本機副本，原訂閱保留在「訂閱管理」" => ("已切换到本地副本，原订阅保留在「订阅管理」", "Switched to a local copy. The original remains under Subscriptions."),
        "此來源已達 512 個節點，無法新增副本" => ("此来源已达 512 个节点，无法新增副本", "Cannot duplicate a node. This source has 512 nodes."),
        "已新增副本，保留原本選取的節點" => ("已新增副本，保留原本选择的节点", "Copy added. The original node is still selected."),
        "已更新節點，可在本機保險庫儲存變更" => ("已更新节点，可在本地保险库保存变更", "Node updated. Save changes in the local vault."),
        // policy
        "規則文字超過 256 KiB" => ("规则文字超过 256 KiB", "Rule text exceeds 256 KiB"),
        "在 MATCH 之後，永遠不會生效" => ("在 MATCH 之后，永远不会生效", "rules after MATCH never take effect"),
        "最多支援 4096 條自訂規則" => ("最多支持 4096 条自定义规则", "Maximum of 4,096 custom rules"),
        "的動作必須是 DIRECT、PROXY 或 REJECT" => ("的动作必须是 DIRECT、PROXY 或 REJECT", "action must be DIRECT, PROXY or REJECT"),
        "有多餘的欄位" => ("有多余的字段", "too many fields"),
        "需要完整執行檔名稱或本機絕對路徑，不接受萬用字元" => ("需要完整可执行文件名称或本地绝对路径，不接受通配符", "use a full executable name or absolute local path without wildcards"),
        "的地理資料集代碼或屬性無效" => ("的地理数据集代码或属性无效", "invalid geographic dataset code or attribute"),
        "的網域無效" => ("的域名无效", "invalid domain"),
        "此版 macOS 僅支援用 Xray-core 套用程式規則。請關閉 TUN 並選擇 Xray-core，或移除程式規則。" => ("此版 macOS 仅支持用 Xray-core 应用程序规则。请关闭 TUN 并选择 Xray-core，或移除程序规则。", "App rules require Xray-core on this version of macOS. Turn off TUN and choose Xray-core, or remove app rules."),
        "TUN 的 GeoIP／GeoSite 規則需要 mihomo" => ("TUN 的 GeoIP／GeoSite 规则需要 mihomo", "GeoIP and GeoSite in TUN mode require mihomo"),
        "GeoIP／GeoSite 規則需要 mihomo 或 Xray-core" => ("GeoIP／GeoSite 规则需要 mihomo 或 Xray-core", "GeoIP and GeoSite require mihomo or Xray-core"),
        "TUN 程式規則需要 mihomo 或 sing-box" => ("TUN 程序规则需要 mihomo 或 sing-box", "App rules in TUN mode require mihomo or sing-box"),
        "程式規則需要 mihomo、Xray-core 或 sing-box" => ("程序规则需要 mihomo、Xray-core 或 sing-box", "App rules require mihomo, Xray-core or sing-box"),
        "sing-box 規則缺失" => ("sing-box 规则缺失", "Missing sing-box rules"),
        "mihomo 規則缺失" => ("mihomo 规则缺失", "Missing mihomo rules"),
        "Xray 規則缺失" => ("Xray 规则缺失", "Missing Xray rules"),
        "Xray 出站缺失" => ("Xray 出站缺失", "Missing Xray outbound"),
        "目前核心不支援進階分流" => ("当前核心不支持高级分流", "This engine does not support advanced routing"),
        "找不到核心目錄" => ("找不到核心目录", "Engine folder not found"),
        "找不到資源目錄" => ("找不到资源目录", "Resource folder not found"),
        "MIMOTRIP_GEO_DIR 必須是本機絕對路徑" => ("MIMOTRIP_GEO_DIR 必须是本地绝对路径", "MIMOTRIP_GEO_DIR must be an absolute local path"),
        "請建立 cores/geo 或在 MIMOTRIP_GEO_DIR 指定本機資料目錄" => ("请建立 cores/geo 或在 MIMOTRIP_GEO_DIR 指定本地数据目录", "Create cores/geo or set MIMOTRIP_GEO_DIR to a local data folder."),
        "mihomo 缺少獨立工作目錄" => ("mihomo 缺少独立工作目录", "mihomo needs a separate working directory"),
        "無法建立地理資料暫存目錄" => ("无法建立地理数据临时目录", "Cannot create a temporary folder for geo data"),
        // quick_rules
        "自動" => ("自动", "Automatic"),
        "直連" => ("直连", "Direct"),
        "代理" => ("代理", "Proxy"),
        "封鎖" => ("封锁", "Block"),
        "請選擇其餘連線的處理方式。" => ("请选择其余连接的处理方式。", "Choose how to route other connections."),
        "單一清單最多 128 KiB。" => ("单一列表最多 128 KiB。", "Each list is limited to 128 KiB."),
        "每組最多 4096 個項目。" => ("每组最多 4096 个项目。", "Each group can contain up to 4,096 items."),
        "請先輸入清單內容。" => ("请先输入列表内容。", "Enter list entries first."),
        "整理後的清單超過 128 KiB。" => ("整理后的列表超过 128 KiB。", "Normalized list exceeds 128 KiB."),
        "請輸入 1 至 32 個字元的群組名稱及有效動作。" => ("请输入 1 至 32 个字符的分组名称及有效动作。", "Enter a group name of 1–32 characters and a valid action."),
        "清單格式有誤。" => ("列表格式有误。", "Invalid list format."),
        "完整網域 / IP" => ("完整域名 / IP", "Exact domain / IP"),
        "含子網域 / IP" => ("含子域名 / IP", "With subdomains / IP"),
        "程式名稱" => ("程序名称", "App name"),
        "未知" => ("未知", "Unknown"),
        "最多保留 16 組清單。" => ("最多保留 16 组列表。", "You can keep up to 16 groups."),
        "啟用的規則合計超過 256 KiB。" => ("启用的规则合计超过 256 KiB。", "Active rules exceed 256 KiB in total."),
        "請重新預覽清單。" => ("请重新预览列表。", "Preview the list again."),
        "已從預覽移除項目。" => ("已从预览移除项目。", "Item removed from preview."),
        "缺少項目。" => ("缺少项目。", "Missing entry."),
        "請選擇比對方式。" => ("请选择匹配方式。", "Choose a matching mode."),
        "一次只能修改一項。" => ("一次只能修改一项。", "Edit one entry at a time."),
        "預覽" => ("预览", "Preview"),
        "請先停止 TUN，再套用群組。" => ("请先停止 TUN，再应用分组。", "Turn off TUN before applying the group."),
        "請先還原系統代理，再套用群組。" => ("请先还原系统代理，再应用分组。", "Restore the system proxy before applying the group."),
        "本機代理已停止，請重新按「套用群組」。" => ("本地代理已停止，请重新按「应用分组」。", "Local proxy stopped. Select Apply group again."),
        "找不到此群組。請重新開啟清單。" => ("找不到此分组。请重新开启列表。", "Group not found. Reopen the list."),
        "請選擇動作。" => ("请选择动作。", "Select an action."),
        "群組名稱已使用，請換一個名稱。" => ("分组名称已使用，请换一个名称。", "Group name already in use. Choose another name."),
        "（群組已停用）" => ("（分组已停用）", " (group disabled)"),
        "已啟用群組。" => ("已启用分组。", "Group enabled."),
        "已停用群組。" => ("已停用分组。", "Group disabled."),
        "已移除群組。" => ("已移除分组。", "Group removed."),
        "已調整群組優先順序。" => ("已调整分组优先顺序。", "Group priority updated."),
        "未知群組操作。" => ("未知分组操作。", "Unknown group action."),
        // rule_qr
        "規則群組分享內容無效。" => ("规则分组分享内容无效。", "Invalid shared rule group."),
        "分享連結超過 1800 位元組，請拆分群組。" => ("分享链接超过 1800 字节，请拆分分组。", "Link exceeds 1,800 bytes. Split the group."),
        "程式名稱群組無法分享。" => ("程序名称分组无法分享。", "App name groups cannot be shared."),
        "請先套用群組。" => ("请先应用分组。", "Apply the group first."),
        "已讀取分享內容。請確認群組和其餘連線設定後再套用。" => ("已读取分享内容。请确认分组和其余连接设置后再应用。", "Shared rules loaded. Review group and default routing settings before applying."),
        // runtime
        "無法建立核心監護程序。" => ("无法建立核心监控进程。", "Could not start the engine monitor."),
        "請指定有效的本機連接埠。" => ("请指定有效的本地端口。", "Enter a valid local port."),
        "無法建立核心設定。" => ("无法建立核心设置。", "Cannot create the engine configuration."),
        "無法啟動核心，請檢查執行檔與權限。" => ("无法启动核心，请检查可执行文件与权限。", "Could not start the engine. Check the executable and permissions."),
        "無法啟動目的地統計。" => ("无法启动目的地统计。", "Cannot start destination tracking."),
        "無法建立本機連線管理介面。" => ("无法建立本地连接管理接口。","Cannot start local connection management."),
        "本機控制埠未就緒，請重試或關閉連線管理。" => ("本地控制端口未就绪，请重试或关闭连接管理。","The local control port is unavailable. Retry or turn off connection management."),
        "Rust Lite 連線管理未就緒，請更新核心或關閉連線管理。" => ("Rust Lite 连接管理未就绪，请更新内核或关闭连接管理。","Update Rust Lite or turn off connection management."),
        "無法開啟核心輸入。" => ("无法开启核心输入。", "Cannot open the engine input."),
        "無法啟動核心設定傳輸。" => ("无法启动核心设置传输。", "Cannot start transferring the engine configuration."),
        "無法傳送核心設定，請檢查核心版本。" => ("无法传送核心设置，请检查核心版本。", "Cannot send configuration. Check the engine version."),
        "無法讀取核心監聽狀態，請檢查 /proc 權限。" => ("无法读取核心监听状态，请检查 /proc 权限。", "Cannot read the engine listener status. Check /proc permissions."),
        "無法查詢核心監聽狀態。" => ("无法查询核心监听状态。", "Cannot check the engine listener status."),
        "無法建立核心程序群組。" => ("无法建立核心进程组。", "Cannot create an engine process group."),
        "無法設定核心自動清理。" => ("无法设置核心自动清理。", "Cannot set up automatic engine cleanup."),
        "無法管理核心程序，已停止啟動。" => ("无法管理核心程序，已停止启动。", "Cannot manage the engine process. Startup canceled."),
        "無法確認 Xray 監聽狀態。" => ("无法确认 Xray 监听状态。", "Cannot verify the Xray listener."),
        "無法讀取本機連接埠。" => ("无法读取本地端口。", "Cannot read the local port."),
        // system_proxy
        "本機 PAC 位址無效" => ("本地 PAC 地址无效", "Invalid local PAC address."),
        "Windows 代理例外清單無效" => ("Windows 代理例外列表无效", "Invalid Windows bypass list."),
        "請輸入網域、*.子網域或 IP，例外清單最多 8192 字節。" => ("请输入域名、*.子域名或 IP，例外列表最多 8192 字节。", "Use domains, *.subdomains or IP addresses. Limit the bypass list to 8192 bytes."),
        "請輸入有效的網域、IP 或 HTTP(S) 網址。" => ("请输入有效的域名、IP 或 HTTP(S) 网址。", "Enter a valid domain, IP address or HTTP(S) URL."),
        "此功能只適用於 Windows。" => ("此功能仅适用于 Windows。", "This feature is available only on Windows."),
        "PAC 的分流模式或本機埠無效。" => ("PAC 的分流模式或本地端口无效。", "Invalid routing mode or local port for PAC."),
        "無法建立 PAC。" => ("无法创建 PAC。", "Could not generate the PAC script."),
        "PAC 超過 512 KiB，請減少規則。" => ("PAC 超过 512 KiB，请减少规则。", "PAC exceeds 512 KiB. Use fewer rules."),
        "PAC 內容為空或超過 512 KiB。" => ("PAC 内容为空或超过 512 KiB。", "The PAC script is empty or exceeds 512 KiB."),
        "無法啟動本機 PAC 服務。" => ("无法启动本地 PAC 服务。", "Could not start the local PAC server."),
        "系統代理輔助程式已中止。" => ("系统代理辅助程序已停止。", "The system proxy helper stopped."),
        "已有系統代理、PAC 或自動偵測設定，未變更 Windows 代理" => ("已有系统代理、PAC 或自动检测设置，未变更 Windows 代理", "Windows proxy unchanged. Existing proxy, PAC or auto-detection settings found."),
        "無法安全備份 Windows 代理設定，未變更設定" => ("无法安全备份 Windows 代理设置，未变更设置", "Cannot back up Windows proxy settings safely. No changes made."),
        "Windows 無法更新代理設定，請檢查權限及系統設定" => ("Windows 无法更新代理设置，请检查权限及系统设置", "Windows cannot update proxy settings. Check permissions and system settings."),
        "Windows 未能重新載入代理設定，請檢查系統代理" => ("Windows 未能重新加载代理设置，请检查系统代理", "Windows could not reload proxy settings. Check the system proxy."),
        "本機代理連接埠無效" => ("本地代理端口无效", "Invalid local proxy port"),
        // traffic
        "缺少本機代理設定" => ("缺少本地代理设置", "Missing local proxy settings"),
        "缺少本機代理入站標籤" => ("缺少本地代理入站标签", "Missing local proxy inbound tag"),
        "無法分配本機統計埠" => ("无法分配本地统计端口", "Cannot allocate a local statistics port"),
        "無法取得本機統計埠" => ("无法取得本地统计端口", "Cannot get the local statistics port"),
        "核心統計政策格式有誤" => ("核心统计政策格式有误", "Invalid engine statistics policy"),
        // vault
        "密碼錯誤或本機資料已損壞" => ("密码错误或本地数据已损坏", "Incorrect password or damaged local data"),
        "無法儲存本機資料，請檢查磁碟空間和存取權限" => ("无法保存本地数据，请检查磁盘空间和访问权限", "Cannot save data. Check disk space and permissions."),
        "找不到使用者資料夾" => ("找不到用户文件夹", "User folder not found"),
        "無法開啟本機執行鎖" => ("无法开启本地运行锁", "Cannot open the local process lock"),
        "MimoTrip 已在執行，請從系統匣開啟原視窗，或先停止 mimo-lite。" => ("MimoTrip 已在运行，请从系统托盘开启原窗口，或先停止 mimo-lite。", "MimoTrip is already running. Open it from the tray or stop mimo-lite first."),
        "無法鎖定本機狀態，請檢查資料夾權限。" => ("无法锁定本地状态，请检查文件夹权限。", "Cannot lock local state. Check folder permissions."),
        "無法刪除本機資料，請檢查存取權限" => ("无法删除本地数据，请检查访问权限", "Cannot delete local data. Check permissions."),
        "密碼至少需要 8 個字元" => ("密码至少需要 8 个字符", "Password must be at least 8 characters"),
        "無法建立金鑰" => ("无法建立密钥", "Could not create a key"),
        "本機資料超過 4 MiB 上限" => ("本地数据超过 4 MiB 上限", "Local data exceeds 4 MiB"),
        "無法產生安全亂數" => ("无法生成安全随机数", "Cannot generate secure random numbers"),
        "無法加密本機資料" => ("无法加密本地数据", "Could not encrypt local data"),
        "無法讀取本機資料" => ("无法读取本地数据", "Could not read local data"),
        "不支援此本機資料格式" => ("不支持此本地数据格式", "Unsupported local data format"),
        // windows_tray
        "找不到 MimoTrip.exe，請重新解壓縮完整的 Windows 套件。" => ("找不到 MimoTrip.exe，请重新解压缩完整的 Windows 套件。", "MimoTrip.exe is missing. Extract the entire Windows package again."),
        "找不到 MimoTrip-ui.exe，請重新解壓縮完整套件。" => ("找不到 MimoTrip-ui.exe，请重新解压缩完整套件。", "MimoTrip-ui.exe is missing. Extract the entire package again."),
        "無法啟動 MimoTrip-ui.exe。" => ("无法启动 MimoTrip-ui.exe。", "Could not start MimoTrip-ui.exe."),
        "無法建立視窗通訊。" => ("无法建立窗口通信。", "Could not connect to the window."),
        "請選擇 128 KiB 以內的 UTF-8 純文字清單。" => ("请选择 128 KiB 以内的 UTF-8 纯文字列表。", "Choose a plain UTF-8 text list up to 128 KiB."),
        "已複製本機代理位址" => ("已复制本地代理地址", "Local proxy address copied"),
        "無法寫入剪貼簿" => ("无法写入剪贴板", "Cannot write to the clipboard"),
        "視窗無法啟動，請確認 MimoTrip.exe 和 MimoTrip-ui.exe 版本相同，並檢查顯示卡驅動程式。" => ("窗口无法启动，请确认 MimoTrip.exe 和 MimoTrip-ui.exe 版本相同，并检查显卡驱动程序。", "Window failed to start. Check that both MimoTrip executables match and verify your graphics driver."),
        // adapters (engine)
        "密碼超過核心長度限制" => ("密码超过核心长度限制", "Password exceeds the engine limit"),
        "目前需要 Xray 的憑證釘選" => ("当前需要 Xray 的证书固定", "Certificate pinning requires Xray"),
        "規則動作無法轉換" => ("规则动作无法转换", "Cannot convert the rule action"),
        "不支援這個協定" => ("不支持这个协议", "Unsupported protocol"),
        "此 VLESS 加密或 flow 需要 Xray" => ("此 VLESS 加密或 flow 需要 Xray", "This VLESS encryption or flow requires Xray"),
        "不支援此 Shadowsocks 封裝" => ("不支持此 Shadowsocks 封装", "Unsupported Shadowsocks encapsulation"),
        "Trojan 需要 TLS" => ("Trojan 需要 TLS", "Trojan requires TLS"),
        "此 gRPC 設定需要 Xray" => ("此 gRPC 设置需要 Xray", "This gRPC configuration requires Xray"),
        "此傳輸模式需要 Xray" => ("此传输模式需要 Xray", "This transport mode requires Xray"),
        "憑證釘選或自訂 REALITY 參數需要 Xray" => ("证书固定或自定义 REALITY 参数需要 Xray", "Certificate pinning or custom REALITY parameters require Xray"),
        "REALITY 選項必須是布林值" => ("REALITY 选项必须是布尔值", "REALITY options must be boolean"),
        // bridge (engine)
        "指令格式錯誤" => ("指令格式错误", "Invalid command format"),
        "未知核心" => ("未知核心", "Unknown engine"),
        "節點設定過大" => ("节点设置过大", "Node settings too large"),
        "每次限用單一節點" => ("每次限用单一节点", "Only one node at a time"),
        "規則不得超過 128 KiB。" => ("规则不得超过 128 KiB。", "Rules cannot exceed 128 KiB."),
        "合併後的規則超過 128 KiB。" => ("合并后的规则超过 128 KiB。", "Merged rules exceed 128 KiB."),
        "手動節點欄位格式錯誤。" => ("手动节点字段格式错误。", "Invalid manual node field format."),
        "節點欄位格式錯誤" => ("节点字段格式错误", "Invalid node field format"),
        "連接埠應介於 1 與 65535。" => ("端口应介于 1 与 65535。", "Port must be between 1 and 65535."),
        "缺少節點名稱" => ("缺少节点名称", "Missing node name"),
        "缺少主機名稱" => ("缺少主机名称", "Missing host name"),
        "設定過大" => ("设置过大", "Configuration too large"),
        "未知可用核心" => ("未知可用核心", "Unknown available engine"),
        "無法產生核心設定" => ("无法生成核心设置", "Could not generate the engine configuration"),
        "請指定測試核心" => ("请指定测试核心", "Select a test engine."),
        "無效的測試埠" => ("无效的测试端口", "Invalid test port"),
        "UDP 回環逾時" => ("UDP 回环超时", "UDP loopback timed out"),
        "本機 UDP 回環驗證失敗" => ("本地 UDP 回环验证失败", "Local UDP loopback check failed"),
        "本機轉發驗證失敗" => ("本地转发验证失败", "Local forwarding check failed"),
        "不支援此指令" => ("不支持此指令", "Unsupported command"),
        // clash (engine)
        "Clash 設定檔超過 512 KiB。" => ("Clash 配置文件超过 512 KiB。", "Clash configuration exceeds 512 KiB."),
        "不支援含有 YAML 錨點或別名的設定檔。" => ("不支持含有 YAML 锚点或别名的配置文件。", "YAML anchors and aliases are unsupported."),
        "Clash 設定格式有誤，請提供單一 YAML 文件，proxies 最多 512 筆。" => ("Clash 设置格式有误，请提供单一 YAML 文件，proxies 最多 512 笔。", "Use a single Clash YAML document with up to 512 proxies."),
        "Clash 設定沒有支援的內嵌代理節點。" => ("Clash 设置没有支持的内嵌代理节点。", "No supported inline proxy nodes in this Clash configuration."),
        "proxies 陣列" => ("proxies 数组", "proxies array"),
        "proxies 超過 512 筆" => ("proxies 超过 512 笔", "More than 512 proxies"),
        // edit (engine)
        "請輸入有效的主機名稱或 IP，不含協定、路徑和連接埠。" => ("请输入有效的主机名称或 IP，不含协议、路径和端口。", "Enter a valid host name or IP without a protocol, path or port."),
        "請提供一條有效的節點分享連結。" => ("请提供一条有效的节点分享链接。", "Enter a valid node share link."),
        "請輸入 1 至 100 個字元的節點名稱。" => ("请输入 1 至 100 个字符的节点名称。", "Enter a node name of 1–100 characters."),
        "無法編輯此節點，請重新匯入。" => ("无法编辑此节点，请重新导入。", "Cannot edit this node. Import it again."),
        "此節點不支援 SNI。" => ("此节点不支持 SNI。", "This node does not support SNI."),
        "請輸入有效的 SNI 主機名稱。" => ("请输入有效的 SNI 主机名称。", "Enter a valid SNI host name."),
        "新的認證資料無效。" => ("新的凭据无效。", "Invalid new credentials."),
        "請只輸入使用者 ID。" => ("请只输入用户 ID。", "Enter only the user ID."),
        "不支援此協定的認證資料。" => ("不支持此协议的凭据。", "Unsupported credentials for this protocol."),
        "無法完整保留原有設定，請檢查 SNI 或改用整條分享連結。" => ("无法完整保留原有设置，请检查 SNI 或改用整条分享链接。", "Cannot preserve all settings. Check SNI or use the full share link."),
        "請選擇支援的協定。" => ("请选择支持的协议。", "Select a supported protocol."),
        "欄位過長或含有控制字元。" => ("字段过长或含有控制字符。", "Field too long or contains control characters."),
        "請輸入使用者 ID 或密碼。" => ("请输入用户 ID 或密码。", "Enter a user ID or password."),
        "Hysteria2 使用 QUIC 傳輸。" => ("Hysteria2 使用 QUIC 传输。", "Hysteria2 uses QUIC transport."),
        "這個協定需要 TLS。" => ("这个协议需要 TLS。", "This protocol requires TLS."),
        "Shadowsocks 不支援額外的 TLS 或傳輸封裝。" => ("Shadowsocks 不支持额外的 TLS 或传输封装。", "Shadowsocks does not support additional TLS or transport encapsulation."),
        "名稱最多 100 個字元。" => ("名称最多 100 个字符。", "Names cannot exceed 100 characters."),
        "請檢查 SNI 主機名稱。" => ("请检查 SNI 主机名称。", "Check the SNI host name."),
        "REALITY 需要 VLESS、SNI 與伺服器公鑰。" => ("REALITY 需要 VLESS、SNI 与服务器公钥。", "REALITY requires VLESS, SNI and a server public key."),
        "Vision 需要 VLESS、TCP 與 TLS 或 REALITY。" => ("Vision 需要 VLESS、TCP 与 TLS 或 REALITY。", "Vision requires VLESS, TCP and either TLS or REALITY."),
        "部分欄位與所選的協定、傳輸或安全設定不相容。" => ("部分字段与所选的协议、传输或安全设置不相容。", "Some fields conflict with the selected protocol, transport or security settings."),
        "請選擇 Shadowsocks 加密方式。" => ("请选择 Shadowsocks 加密方式。", "Select a Shadowsocks cipher."),
        "請檢查 REALITY 公鑰、Short ID 和傳輸方式。" => ("请检查 REALITY 公钥、Short ID 和传输方式。", "Check the REALITY public key, short ID and transport."),
        "節點設定不完整或不支援此傳輸方式。" => ("节点设置不完整或不支持此传输方式。", "Incomplete node settings or unsupported transport."),
        "節點設定過大。" => ("节点设置过大。", "Node settings too large."),
        // lib (engine)
        "自動選擇" => ("自动选择", "Automatic"),
        "分流模式或規則大小不符" => ("分流模式或规则大小不符", "Invalid routing mode or rule size"),
        "本機連接埠應介於 1024 與 65535" => ("本地端口应介于 1024 与 65535", "Local port must be between 1024 and 65535"),
        "請先匯入節點" => ("请先导入节点", "Import nodes first."),
        "目的地觀察需要 Xray-core，請關閉目的地觀察或選擇 Xray-core" => ("目的地观察需要 Xray-core，请关闭目的地观察或选择 Xray-core", "Select Xray-core or turn off destination tracking."),
        "未找到可用核心，請檢查應用程式的 cores 目錄" => ("未找到可用核心，请检查应用程序的 cores 目录", "No available engine found. Check the app's cores folder."),
        // routing (engine)
        "Xray 設定格式錯誤" => ("Xray 设置格式错误", "Invalid Xray configuration"),
        "找不到代理出站設定" => ("找不到代理出站设置", "Proxy outbound settings not found"),
        "未知的分流模式" => ("未知的分流模式", "Unknown routing mode"),
        "應包含類型、目標及動作，以半形逗號分隔" => ("应包含类型、目标及动作，以半形逗号分隔", "include type, target and action separated by commas"),
        "的網域名稱無效" => ("的域名名称无效", "invalid domain name"),
        "的網域關鍵字無效" => ("的域名关键字无效", "invalid domain keyword"),
        "的 IP 版本、網段位址或前綴長度無效" => ("的 IP 版本、网段地址或前缀长度无效", "invalid IP version, network address or prefix length"),
        "的規則類型不受支援" => ("的规则类型不受支持", "unsupported rule type"),
        // routing_share (engine)
        "目前沒有可共用的規則。" => ("当前没有可共享的规则。", "No rules to share."),
        "共用規則最多 128 KiB、4096 條。" => ("共享规则最多 128 KiB、4096 条。", "Shared rules are limited to 128 KiB and 4,096 rules."),
        "匯入檔案最多 128 KiB，本機規則最多 256 KiB。" => ("导入文件最多 128 KiB，本地规则最多 256 KiB。", "Import files cannot exceed 128 KiB. Local rules cannot exceed 256 KiB."),
        "找不到可匯入的共用規則。" => ("找不到可导入的共享规则。", "No shared rules to import."),
        "最多支援 4096 條自訂規則。" => ("最多支持 4096 条自定义规则。", "Up to 4,096 custom rules are supported."),
        "合併後的規則超過 256 KiB。" => ("合并后的规则超过 256 KiB。", "Merged rules exceed 256 KiB."),
        // subscription (engine)
        "找不到支援的節點。請使用分享連結、Base64、SIP008 或 Xray JSON 訂閱。" => ("找不到支持的节点。请使用分享链接、Base64、SIP008 或 Xray JSON 订阅。", "No supported nodes. Use a share link, Base64, SIP008 or Xray JSON subscription."),
        "單次最多匯入 512 個節點。" => ("单次最多导入 512 个节点。", "Import up to 512 nodes at once."),
        "訂閱 JSON 格式有誤。" => ("订阅 JSON 格式有误。", "Invalid subscription JSON."),
        "請貼上訂閱或節點連結。" => ("请粘贴订阅或节点链接。", "Paste a subscription or node link."),
        "僅支援 SIP008 第 1 版訂閱。" => ("仅支持 SIP008 第 1 版订阅。", "Only SIP008 version 1 is supported."),
        "SIP008 伺服器清單格式有誤。" => ("SIP008 服务器列表格式有误。", "Invalid SIP008 server list."),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{Language::*, PATTERNS, translate};

    #[test]
    fn messages_are_localized_without_rewriting_values() {
        let source = "已匯入 12 個節點";
        assert_eq!(translate(Hant, source), source);
        assert_eq!(translate(Hans, source), "已导入 12 个节点");
        assert_eq!(translate(En, source), "Nodes imported: 12");
        assert_eq!(
            translate(En, "規則第 7 行位於 MATCH 之後，永遠不會生效"),
            "Rule on line 7: rules after MATCH never take effect"
        );
        assert_eq!(
            translate(En, "規則第 3 行的網域無效"),
            "Rule on line 3: invalid domain"
        );
        assert_eq!(
            translate(En, "本機代理已重新啟動。已啟用群組。 · sing-box"),
            "Local proxy restarted. Group enabled. · sing-box"
        );
        assert_eq!(
            translate(En, "直連   ·   完整網域 / IP   ·   9 項"),
            "Direct   ·   Exact domain / IP   ·   9 items"
        );
        assert_eq!(
            translate(
                En,
                "剩餘 2 GB / 8 GB   ·   2028-07-09 到期（UTC）   ·   建議每 4 小時更新"
            ),
            "Remaining 2 GB / 8 GB   ·   Expires 2028-07-09 (UTC)   ·   Refresh every 4 h"
        );
        assert_eq!(
            translate(En, "無法讀取 本機代理已啟動"),
            "Cannot read 本機代理已啟動"
        );
        for label in [
            "香港 01",
            "已匯入 香港 個節點",
            "https://example.com/節點",
            "本機代理已啟動.md",
        ] {
            assert_eq!(translate(En, label), label);
        }
    }

    #[test]
    fn placeholders_match_the_message_fields() {
        for &(source, hans, en, fields) in PATTERNS {
            assert!(fields.len() <= 3);
            for text in [source, hans, en] {
                assert_eq!(text.matches("{}").count(), fields.len(), "{text}");
            }
        }
    }
}
