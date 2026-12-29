import Darwin
import Foundation

/// Evaluate the ordered, normalized matchers produced by the shared Rust engine.
/// The plan is data only. This never starts a proxy or performs DNS lookups.
enum RuleQuick {
    enum Action: String, CaseIterable, Identifiable {
        case reject = "REJECT", direct = "DIRECT", proxy = "PROXY"
        var id: String { rawValue }
        var label: String {
            switch self {
            case .reject: return MLS("封鎖")
            case .direct: return MLS("直連")
            case .proxy: return MLS("代理")
            }
        }
    }

    struct Batch {
        var additions: [String] = []
        var duplicates = 0
        var conflicts = 0
    }

    struct Match {
        let action: Action
        let number: Int?
        let line: String?
    }

    private struct Issue: LocalizedError {
        let message: String
        init(_ message: String) { self.message = message }
        var errorDescription: String? { message }
    }

    private enum Condition: Hashable {
        case exact(String), suffix(String), keyword(String)
        case network([UInt8], Int)
        case fallback

        func matches(domain: String?, address: [UInt8]?) -> Bool {
            switch self {
            case .exact(let name):
                return domain == name
            case .suffix(let name):
                guard let domain else { return false }
                return domain == name || domain.hasSuffix("." + name)
            case .keyword(let word):
                return domain?.contains(word) == true
            case .network(let subnet, let bits):
                guard let address, address.count == subnet.count else { return false }
                let whole = bits / 8, partial = bits % 8
                guard address.prefix(whole).elementsEqual(subnet.prefix(whole)) else { return false }
                if partial == 0 { return true }
                let mask = UInt8.max << (8 - partial)
                return (address[whole] & mask) == (subnet[whole] & mask)
            case .fallback:
                return true
            }
        }
    }

    private struct Entry {
        let condition: Condition
        let action: Action
    }

    private static let invalidPlan = Issue(MLS("目前無法讀取分流規則，請先檢查規則格式。"))

    private static func ip(_ text: String) -> [UInt8]? {
        guard !text.utf8.contains(0) else { return nil }
        let ipv6 = text.contains(":")
        var bytes = [UInt8](repeating: 0, count: ipv6 ? 16 : 4)
        let result = bytes.withUnsafeMutableBytes {
            inet_pton(ipv6 ? AF_INET6 : AF_INET, text, $0.baseAddress!)
        }
        return result == 1 ? bytes : nil
    }

    private static func compile(_ rows: [String]) throws -> [Entry] {
        let rules = rows.joined(separator: "\n")
        guard rules.utf8.count <= 128 * 1024 else { throw Issue(MLS("規則總長度不得超過 128 KiB。")) }
        // plan requires a node even for an offline rules preview. Never use a saved profile.
        let (_, plan) = try EngineBridge.plan(.xray, mode: "rule",
            input: "vless://00000000-0000-4000-a000-000000000001@127.0.0.1:10818", rules: rules)
        guard let routing = plan["routing"] as? EngineBridge.Object,
              let routes = routing["rules"] as? [EngineBridge.Object] else { throw invalidPlan }
        var entries: [Entry] = []
        // The compiler groups adjacent domains or CIDRs of the same action.
        // Expand each group in original order to preserve the displayed rule number.
        for route in routes {
            guard let tag = route["outboundTag"] as? String,
                  let action = Action(rawValue: tag.uppercased()) else { throw invalidPlan }
            if let domains = route["domain"] as? [String] {
                for item in domains {
                    let condition: Condition
                    if item.hasPrefix("full:") { condition = .exact(String(item.dropFirst(5))) }
                    else if item.hasPrefix("domain:") { condition = .suffix(String(item.dropFirst(7))) }
                    else { condition = .keyword(item) }
                    entries.append(Entry(condition: condition, action: action))
                }
            } else if let ranges = route["ip"] as? [String] {
                for item in ranges {
                    let fields = item.split(separator: "/")
                    guard fields.count == 2, let bytes = ip(String(fields[0])),
                          let count = Int(fields[1]), (0...(bytes.count * 8)).contains(count)
                    else { throw invalidPlan }
                    entries.append(Entry(condition: .network(bytes, count), action: action))
                }
            } else if route["network"] as? String == "tcp,udp" {
                entries.append(Entry(condition: .fallback, action: action))
            } else { throw invalidPlan }
        }
        let explicit = rows.last?.split(separator:",").first?.trimmingCharacters(in:.whitespaces).uppercased() == "MATCH"
        guard (explicit ? entries.count == rows.count : entries.count > rows.count),
              entries.last?.condition == .fallback else { throw invalidPlan }
        return entries
    }

    private static func active(_ rows: [String]) -> [String] {
        rows.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty && !$0.hasPrefix("#") }
    }

    static func test(_ input: String, rules: [String]) throws -> Match {
        let target = input.trimmingCharacters(in: .whitespacesAndNewlines)
        let invalidTarget = Issue(MLS("請輸入單一網域、IPv4 或 IPv6 位址，不含網址、連接埠或網段前綴。"))
        guard !target.isEmpty, target.utf8.count <= 1024, !target.contains(","),
              !target.contains(where: \.isNewline) else { throw invalidTarget }
        let address = ip(target)
        var domain: String?
        if address == nil {
            guard let canonical = try? compile(["DOMAIN,\(target),DIRECT"]).first,
                  case let .exact(name) = canonical.condition else { throw invalidTarget }
            domain = name
        } else if let address, address.count == 16, address.prefix(10).allSatisfy({ $0 == 0 }),
                  address[10] == 255, address[11] == 255 {
            throw Issue(MLS("IPv4 映射位址請改用原始 IPv4 位址測試。"))
        }
        let rows = active(rules)
        for (index, entry) in try compile(rows).enumerated()
            where entry.condition.matches(domain: domain, address: address) {
            if index < rows.count {
                return Match(action: entry.action, number: index + 1, line: rows[index])
            }
            return Match(action: entry.action, number: nil, line: nil)
        }
        throw invalidPlan
    }

    static func batch(_ text: String, action: Action, suffix: Bool, rules: [String]) throws -> Batch {
        guard text.utf8.count <= 128 * 1024 else { throw Issue(MLS("每份清單最多 128 KiB。")) }
        let kind = suffix ? "DOMAIN-SUFFIX" : "DOMAIN"
        var staged: [String] = []
        var sourceLines: [Int] = []
        for (i, input) in text.drop(while: { $0 == "\u{feff}" })
            .split(omittingEmptySubsequences: false, whereSeparator: \.isNewline).enumerated() {
            let name = input.trimmingCharacters(in: .whitespaces)
            if name.isEmpty || name.hasPrefix("#") { continue }
            guard !name.contains(",") else { throw Issue(MLS("第 %d 行只可填寫一個網域。", i + 1)) }
            guard staged.count < 4096 else { throw Issue(MLS("每次最多匯入 4,096 個網域。")) }
            staged.append("\(kind),\(name),\(action.rawValue)")
            sourceLines.append(i + 1)
        }
        guard !staged.isEmpty else { throw Issue(MLS("請先輸入網域，每行一個。")) }
        let incoming: [Entry]
        do {
            incoming = try compile(staged)
        } catch {
            if staged.joined(separator: "\n").utf8.count > 128 * 1024 { throw error }
            // Locate the failed row without thousands of FFI calls or parsing error wording.
            func isValid(_ count: Int) -> Bool {
                let input = staged.prefix(count).joined(separator: "\n")
                return (try? EngineBridge.command(["op":"validate", "input":input])) != nil
            }
            if isValid(staged.count) { throw error }
            var low = 0, high = staged.count
            while high - low > 1 {
                let mid = (low + high) / 2
                if isValid(mid) { low = mid } else { high = mid }
            }
            throw Issue(MLS("第 %d 行的網域無效。請移除網址、萬用字元或 IP 位址。", sourceLines[low]))
        }
        let old = active(rules)
        var seen: [Condition: Action] = [:]
        for item in try compile(old).prefix(old.count) where seen[item.condition] == nil {
            seen[item.condition] = item.action
        }
        var result = Batch()
        for item in incoming.prefix(staged.count) {
            if let existing = seen[item.condition] {
                if existing == action { result.duplicates += 1 } else { result.conflicts += 1 }
                continue
            }
            let name: String
            switch item.condition {
            case .exact(let value), .suffix(let value): name = value
            default: throw invalidPlan
            }
            seen[item.condition] = action
            result.additions.append("\(kind),\(name),\(action.rawValue)")
        }
        guard old.count + result.additions.count <= 4096 else { throw Issue(MLS("合併後超過 4,096 條規則。")) }
        guard (rules + result.additions).joined(separator: "\n").utf8.count <= 128 * 1024
        else { throw Issue(MLS("合併後的規則超過 128 KiB。")) }
        return result
    }
}
