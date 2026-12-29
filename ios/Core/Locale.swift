import Foundation

// SwiftUI resolves literal keys via Localizable.strings. Use this for runtime strings,
// including text in view models and extensions, with the same bundle preference.
func MLS(_ key: String, _ arguments: CVarArg...) -> String {
    let value = Bundle.main.localizedString(forKey: key, value: key, table: nil)
    if arguments.isEmpty { return value }
    return String(format: value, locale: Locale.current, arguments: arguments)
}

func engineMessage(_ message: String) -> String {
    // Keep the Rust bridge stable and format only known messages. Never use
    // the text from the bridge as a printf template.
    for prefix in ["規則第 ", "匯入第 "] where message.hasPrefix(prefix) {
        let body = message.dropFirst(prefix.count)
        let digits = body.prefix { $0.isASCII && $0.isNumber }
        let rest = body.dropFirst(digits.count)
        if let number = Int32(digits), number > 0, rest.hasPrefix(" 行") {
            let issue = String(rest.dropFirst(2))
            if prefix == "規則第 ", !issue.isEmpty {
                return MLS("規則第 %d 行%@", number, MLS(issue))
            }
            if prefix == "匯入第 ", issue == "與相同條件的動作衝突，請先調整規則。" {
                return MLS("匯入第 %d 行與相同條件的動作衝突，請先調整規則。", number)
            }
        }
    }
    for core in ["Xray-core", "sing-box", "mihomo", "Rust Lite"] {
        if message == "此裝置未安裝 \(core)，請選擇其他核心" {
            return MLS("此裝置未安裝 %@，請選擇其他核心", core)
        }
        let prefix = core + " 無法套用此設定，"
        if message.hasPrefix(prefix) {
            let reason = String(message.dropFirst(prefix.count))
            return MLS("%@ 無法套用此設定，%@", core, MLS(reason))
        }
    }
    return MLS(message)
}
