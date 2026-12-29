import Foundation

/// A saved filter, independent of a subscription's current node IDs and credentials.
struct SmartGroup: Codable, Equatable, Identifiable {
    enum Scope: String, Codable, CaseIterable {
        case all, name, host
    }

    enum Issue: String, LocalizedError {
        case name = "請輸入 1 至 32 個字的群組名稱。"
        case kind = "請選擇支援的協定。"
        case empty = "請選擇協定，或輸入至少一個關鍵字。"
        case keyword = "每個關鍵字限 64 個字，請勿輸入連結或控制字元。"
        case count = "包含與排除各可設定最多 12 個關鍵字。"
        case conflict = "同一個關鍵字不能同時包含和排除。"
        case limit = "最多可建立 24 個群組。請先刪除不需要的群組。"
        case duplicate = "已有同名的群組，請換個名稱。"
        case identity = "群組識別碼重複，請重新建立群組。"
        var errorDescription: String? { MLS(rawValue) }
    }

    static let limit = 24
    static let kinds = ["vless", "vmess", "trojan", "shadowsocks", "hysteria"]
    let id: UUID
    let name: String
    let kind: String
    let scope: Scope
    let include: [String]
    let exclude: [String]

    init(id: UUID = UUID(), name: String, kind: String = "", scope: Scope = .all,
         include: [String] = [], exclude: [String] = []) throws {
        let title = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard Self.valid(title, max: 32) else { throw Issue.name }
        let protocolName = Self.canonical(kind.trimmingCharacters(in: .whitespacesAndNewlines))
        guard protocolName.isEmpty || Self.kinds.contains(protocolName) else { throw Issue.kind }
        let positive = try Self.keywords(include)
        let negative = try Self.keywords(exclude)
        guard !positive.isEmpty || !negative.isEmpty || !protocolName.isEmpty else { throw Issue.empty }
        let rejected = Set(negative.map { $0.lowercased() })
        guard !positive.contains(where: { rejected.contains($0.lowercased()) }) else { throw Issue.conflict }
        self.id = id
        self.name = title
        self.kind = protocolName
        self.scope = scope
        self.include = positive
        self.exclude = negative
    }

    init(from decoder: Decoder) throws {
        let data = try decoder.container(keyedBy: CodingKeys.self)
        try self.init(id: data.decode(UUID.self, forKey: .id),
                      name: data.decode(String.self, forKey: .name),
                      kind: data.decode(String.self, forKey: .kind),
                      scope: data.decode(Scope.self, forKey: .scope),
                      include: data.decode([String].self, forKey: .include),
                      exclude: data.decode([String].self, forKey: .exclude))
    }

    static func validate(_ groups: [SmartGroup]) throws {
        guard groups.count <= limit else { throw Issue.limit }
        guard Set(groups.map(\.id)).count == groups.count else { throw Issue.identity }
        guard Set(groups.map { $0.name.lowercased() }).count == groups.count else { throw Issue.duplicate }
    }

    private static func valid(_ text: String, max: Int) -> Bool {
        !text.isEmpty && text.utf8.count <= max * 8 && text.count <= max &&
        !text.contains("://") && text.rangeOfCharacter(from: .controlCharacters.union(.newlines)) == nil
    }

    private static func keywords(_ fields: [String]) throws -> [String] {
        var result: [String] = []
        var seen = Set<String>()
        let delimiters = CharacterSet(charactersIn: ",，、\n\r")
        for field in fields {
            guard field.utf8.count <= 8192 else { throw Issue.keyword }
            for raw in field.components(separatedBy: delimiters) {
                let term = raw.trimmingCharacters(in: .whitespacesAndNewlines)
                if term.isEmpty { continue }
                guard valid(term, max: 64) else { throw Issue.keyword }
                if seen.insert(term.lowercased()).inserted { result.append(term) }
                guard result.count <= 12 else { throw Issue.count }
            }
        }
        return result
    }

    private static func canonical(_ kind: String) -> String {
        let value = kind.lowercased()
        switch value {
        case "ss": return "shadowsocks"
        case "hy2", "hysteria2": return "hysteria"
        default: return value
        }
    }

    func matches(_ node: ProxyNode) -> Bool {
        let protocolName = Self.canonical(node.kind)
        guard kind.isEmpty || protocolName == kind else { return false }
        func contains(_ term: String) -> Bool {
            func hit(_ text: String) -> Bool {
                text.range(of: term, options: [.caseInsensitive, .literal]) != nil
            }
            switch scope {
            case .name: return hit(node.name)
            case .host: return hit(node.host)
            case .all:
                return hit(node.name) || hit(node.host) ||
                       hit(protocolName == "hysteria" ? "hysteria2" : protocolName)
            }
        }
        return !exclude.contains(where: contains) && (include.isEmpty || include.contains(where: contains))
    }
}
