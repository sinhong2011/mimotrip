// Build with ios/Core/Engine.swift, ios/App/RuleFile.swift and the host MimoEngine archive.
import Foundation

@main
struct RuleFileTests {
    static func main() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let old = ["# local notes", "DOMAIN-SUFFIX,example.org,DIRECT", "DOMAIN,blocked.test,REJECT"]
        let sample = "\u{feff}# remote notes\r\ndomain,Blocked.test,BLOCK\r\nDOMAIN,api.example.org,PROXY\r\nDOMAIN,api.example.org,PROXY\r\nIP-CIDR,192.0.2.0/24,DIRECT\r\n"
        let expected = ["DOMAIN,api.example.org,PROXY", "IP-CIDR,192.0.2.0/24,DIRECT"]
        func file(_ data: Data, ext: String = "txt") throws -> URL {
            let path = directory.appendingPathComponent("sample." + ext)
            try data.write(to: path)
            return path
        }
        func reject(_ data: Data, ext: String = "txt") throws {
            let path = try file(data, ext: ext)
            do {
                _ = try RuleFile.preview(path, rules: old)
                preconditionFailure("Invalid rule file accepted")
            } catch {}
        }

        for ext in ["list", "CSV", "txt"] {
            let path = try file(Data(sample.utf8), ext: ext)
            let first = try RuleFile.preview(path, rules: old)
            precondition(first.existingCount == 2 && first.duplicates == 2)
            precondition(first.additions == expected)
            let next = try RuleFile.preview(path, rules: old + first.additions)
            precondition(next.additions.isEmpty && next.duplicates == 4)
        }
        let text = try RuleFile.exportText(old + expected)
        precondition(!text.contains("notes"))
        let restored = try RuleFile.preview(file(Data(text.utf8)), rules: [])
        precondition(restored.additions == Array(old.dropFirst()) + expected)
        let exact = "DOMAIN,example.test,DIRECT\n#"
        let full = exact + String(repeating: "x", count: RuleFile.limit - exact.utf8.count)
        let atLimit = try RuleFile.preview(file(Data(full.utf8)), rules: [])
        precondition(atLimit.additions == ["DOMAIN,example.test,DIRECT"])
        try reject(Data((full + "x").utf8))
        try reject(Data(sample.utf8), ext: "json")
        try reject(Data([0xc3, 0x28]))
        try reject(Data([0, 0]))
        for input in ["", "# empty", "example.org", "type,value,action", "MATCH,PROXY",
                      "DOMAIN,valid.test,PROXY\nDOMAIN,blocked.test,DIRECT",
                      "DOMAIN,valid.test,PROXY\nDOMAIN,invalid name,DIRECT"] {
            try reject(Data(input.utf8))
        }
        print("RuleFileTests passed")
    }
}
