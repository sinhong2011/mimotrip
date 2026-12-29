// Host test. Link the same Engine.swift, Profiles.swift and host archive as NodeIndexTests.
import Foundation

@main
struct SmartGroupsTests {
    static func main() throws {
        func node(_ name: String, _ host: String, _ kind: String = "vless") -> ProxyNode {
            ProxyNode(id: UUID(), name: name, host: host, port: 443, kind: kind,
                      transport: "grpc", security: "reality", link: "fixture-only")
        }
        func reject(_ issue: SmartGroup.Issue, _ action: () throws -> Void) throws {
            do {
                try action()
                preconditionFailure("Invalid filter accepted")
            } catch let error as SmartGroup.Issue {
                precondition(error == issue)
            }
        }

        let a = node("東京 A", "jp.example.test")
        let b = node("大阪 維護", "jp.example.test")
        let c = node("Taipei", "TW.example.test", "trojan")
        let group = try SmartGroup(name: " 亞洲 ", include: ["東京、大阪，taiPEi\ntaipei", "東京"],
                                   exclude: ["維護"])
        precondition(group.name == "亞洲" && group.include == ["東京", "大阪", "taiPEi"])
        precondition([a,b,c].filter(group.matches) == [a,c])
        let exact = try SmartGroup(name: "日本", kind: "VLESS", scope: .host, include: ["JP."])
        precondition(exact.matches(a) && !exact.matches(c))
        precondition(!exact.matches(node("JP.", "tw.example.test")))
        precondition(!exact.matches(node("東京", "jp.example.test", "vmess")))
        let byName = try SmartGroup(name: "名稱", scope: .name, include: ["tw."])
        precondition(!byName.matches(c))
        let byKind = try SmartGroup(name: "協定", include: ["TROJAN"])
        precondition(byKind.matches(c))
        let byAlias = try SmartGroup(name: "UDP", kind: "HY2")
        precondition(byAlias.matches(node("一", "jp.example.test", "hysteria")))
        precondition(byAlias.matches(node("二", "jp.example.test", "hysteria2")))
        let excludeOnly = try SmartGroup(name: "可用", exclude: ["維護"])
        precondition(excludeOnly.matches(a) && !excludeOnly.matches(b))
        let literal = try SmartGroup(name: "特殊符號", include: ["[A].*", "A B"])
        precondition(!literal.matches(a))
        precondition(literal.matches(node("[a].*", "a.example.test")))
        precondition(literal.matches(node("a b", "a.example.test")))
        let privateFields = try SmartGroup(name: "欄位限制", include: ["fixture-only", "443", "grpc", "reality"])
        precondition(!privateFields.matches(a))

        let stored = try JSONEncoder().encode(group)
        let restored = try JSONDecoder().decode(SmartGroup.self, from: stored)
        precondition(restored == group)
        let edit = try SmartGroup(id: group.id, name: "新名稱", kind: "ss")
        precondition(edit.id == group.id && edit.kind == "shadowsocks")
        try reject(.identity) { try SmartGroup.validate([group, edit]) }
        try reject(.duplicate) {
            let other = try SmartGroup(name: " asia ", kind: "ss")
            try SmartGroup.validate([other, SmartGroup(name: "ASIA", kind: "vmess")])
        }
        try reject(.name) { _ = try SmartGroup(name: "   ", kind: "vless") }
        try reject(.name) { _ = try SmartGroup(name: String(repeating: "字", count: 33), kind: "ss") }
        try reject(.kind) { _ = try SmartGroup(name: "無效", kind: "udp") }
        try reject(.empty) { _ = try SmartGroup(name: "空白", include: [",、，"]) }
        try reject(.conflict) { _ = try SmartGroup(name: "衝突", include: ["JP"], exclude: ["jp"]) }
        try reject(.keyword) { _ = try SmartGroup(name: "過長", include: [String(repeating: "a", count: 65)]) }
        try reject(.count) { _ = try SmartGroup(name: "過多", exclude: (0...12).map { String($0) }) }
        var many = try (0..<24).map { try SmartGroup(name: "群組 \($0)", kind: "vless") }
        try SmartGroup.validate(many)
        many.append(group)
        try reject(.limit) { try SmartGroup.validate(many) }
        var corrupt = try JSONSerialization.jsonObject(with: stored) as! [String: Any]
        corrupt["name"] = ""
        let invalid = try JSONSerialization.data(withJSONObject: corrupt)
        try reject(.name) { _ = try JSONDecoder().decode(SmartGroup.self, from: invalid) }
        print("SmartGroupsTests passed")
    }
}
