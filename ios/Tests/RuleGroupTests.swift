// swiftc -swift-version 5 ios/App/RuleGroupModel.swift ios/Tests/RuleGroupTests.swift -o rule-group-tests
import Foundation

@main
struct RuleGroupTests {
    static func main() throws {
        typealias Group = RuleGroupModel
        func reject(_ expected: Group.Issue, _ operation: () throws -> Void) {
            do { try operation(); preconditionFailure("unexpectedly accepted input") }
            catch { precondition(error as? Group.Issue == expected) }
        }
        let input = "\u{feff}# notes\r\n EXAMPLE.org.,\\\r\nexample.org, API.EXAMPLE.ORG，\n" +
            "192.0.2.4,192.0.2.4/32, 192.0.2.0/24 # inline, ignored\n" +
            "2001:db8::1, 2001:0DB8::1/128, 2001:DB8::/32,\n"
        let parsed = try Group.parse(input)
        precondition(parsed.duplicates == 3 && parsed.count == 6 && parsed.networks == 4)
        let group = try Group(name: "  工作 🌱 ", action: "PROXY", enabled: true, suffix: true, targets: parsed)
        precondition(group.name == "工作 🌱")
        precondition(group.rows == [
            "DOMAIN-SUFFIX,example.org,PROXY", "DOMAIN-SUFFIX,api.example.org,PROXY",
            "IP-CIDR,192.0.2.4/32,PROXY", "IP-CIDR,192.0.2.0/24,PROXY",
            "IP-CIDR6,2001:db8::1/128,PROXY", "IP-CIDR6,2001:db8::/32,PROXY"
        ])
        let exact = try Group(name: "Exact", action: "DIRECT", enabled: true, suffix: false,
                              targets: Group.parse("local, example.org"))
        precondition(exact.rows == ["DOMAIN,local,DIRECT", "DOMAIN,example.org,DIRECT"])
        let idn = try Group.parse("例子.測試, xn--fsqu00a.xn--g6w251d")
        precondition(idn.count == 1 && idn.duplicates == 1)

        var paused = group
        paused.enabled = false
        paused.action = "REJECT"
        precondition(paused.count == group.count && paused.rows.isEmpty)
        precondition(paused.source.split(separator: "\n").allSatisfy { $0.hasPrefix("#") })
        for item in [group, exact, paused] {
            let block = item.source.components(separatedBy: "\n")
            let book = ["# note"] + block + ["MATCH,REJECT"]
            let restored = Group.parsePrefix(book.dropFirst())
            precondition(restored?.group == item && restored?.consumed == block.count)
            precondition(restored?.group.source == item.source)
            precondition(!item.source.contains("MATCH,"))
            precondition(Group.parsePrefix(block.dropLast()) == nil)
            var edited = block
            edited[1] = "DOMAIN-SUFFIX,changed.test,PROXY"
            precondition(Group.parsePrefix(edited[...]) == nil)
            edited = block
            edited.swapAt(1, 2)
            precondition(Group.parsePrefix(edited[...]) == nil)
            edited = block
            edited[0] += "!"
            precondition(Group.parsePrefix(edited[...]) == nil)
            edited = block
            edited.insert("MATCH,PROXY", at: 1)
            precondition(Group.parsePrefix(edited[...]) == nil)
        }
        paused.enabled = true
        precondition(paused.rows.count == 6 && paused.rows.allSatisfy { $0.hasSuffix(",REJECT") })
        reject(.missingName) { _ = try Group(name: " ", action: "DIRECT", enabled: true, suffix: true, targets: parsed) }
        reject(.invalidName) { _ = try Group(name: "a\nb", action: "DIRECT", enabled: true, suffix: true, targets: parsed) }
        reject(.invalidAction) { _ = try Group(name: "a", action: "MATCH", enabled: true, suffix: true, targets: parsed) }
        reject(.empty) { _ = try Group.parse("# ignored\n\n ,,,") }
        reject(.tooLarge) { _ = try Group.parse(String(repeating: "x", count: Group.byteLimit + 1)) }
        reject(.tooMany) { _ = try Group.parse((0...4096).map { "x\($0).test" }.joined(separator: ",")) }
        for bad in ["https://example.org", "user@example.org", "a%2eb", "a..b", "host:443", "*.example.org",
                    "192.0.2.999", "127.1", "0x7f000001", "192.0.2.4/24", "192.0.2.0/33", "192.0.2.4/032",
                    "::ffff:192.0.2.4", "2001:db8::/129", "2001:db8::1/32", "fe80::1%en0", "host/1",
                    "a\u{0}b", "10.0.0.1\u{0}more"] {
            reject(.invalidTarget(line: 3, position: 2)) { _ = try Group.parse("# header\n\nok.test,\(bad)") }
        }
        try checkSharing(group, exact)
        print("Rule group tests passed")
    }

    static func checkSharing(_ group: RuleGroupModel, _ exact: RuleGroupModel) throws {
        typealias Share = RuleGroupModel.Shared
        let prefix = "mimotrip://rules/v1/"
        let example = prefix + "eyJuYW1lIjoiQUkiLCJzdWZmaXgiOnRydWUsImFjdGlvbiI6IlBST1hZIiwiZmFsbGJhY2siOiJESVJFQ1QiLCJlbnRyaWVzIjpbImV4YW1wbGUuY29tIl19"
        let known = try Share.decode(example)
        precondition(known.group.name == "AI" && known.group.rows == ["DOMAIN-SUFFIX,example.com,PROXY"])
        precondition(known.fallback == "DIRECT")
        precondition(Share.recognizes(example) && !Share.recognizes("https://example.com"))

        var paused = group
        paused.enabled = false
        paused.action = "REJECT"
        paused.name = #"Test "Group": {,} 🌱"#
        for item in [group, exact, paused] {
            for fallback in ["", "DIRECT", "PROXY", "REJECT"] {
                let link = try Share(group: item, fallback: fallback).link()
                precondition(link.hasPrefix(prefix) && link.utf8.count <= 1800)
                precondition(link.dropFirst(prefix.count).allSatisfy {
                    $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_")
                })
                let restored = try Share.decode(link)
                var expected = item
                expected.enabled = true
                precondition(restored.group == expected && restored.fallback == fallback)
            }
        }

        func link(_ json: String) -> String {
            prefix + Data(json.utf8).base64EncodedString().replacingOccurrences(of: "=", with: "")
                .replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "+", with: "-")
        }
        let json = #"{"name":"AI","suffix":true,"action":"PROXY","fallback":"DIRECT","entries":["example.com"]}"#
        precondition(link(json) == example)
        for invalid in [prefix, prefix + "!#$", example + "=", example + "#tag",
                        example.replacingOccurrences(of: "/v1/", with: "/v2/"),
                        prefix + String(repeating: "x", count: 1801 - prefix.count)] {
            precondition(Share.recognizes(invalid) && (try? Share.decode(invalid)) == nil)
        }
        for (pattern, replacement) in [
            ("AI", ""), ("AI", String(repeating: "🌱", count: 33)), ("AI", "a\\nb"),
            ("AI", "https://example.com"),
            ("true", "1"), ("true", #""true""#), ("PROXY", "AUTO"), ("DIRECT", "BLOCK"),
            ("example.com", "PROCESS-NAME,Example,PROXY"), ("example.com", "https://example.org"),
            ("example.com", "one.test,two.test"), ("example.com", "one.test\\ntwo.test"),
            ("example.com", "example.org#hidden"), ("example.com", "192.0.2.1/24"),
            (#""example.com""#, ""), (#""example.com""#, "null"), (#""example.com""#, #""example.com","#),
            (#""suffix":true,"#, ""), ("}", #","enabled":true}"#), ("}", #","name":"other"}"#),
            ("}", #","node":"ignored"}"#), ("}", ",}")
        ] {
            let invalid = link(json.replacingOccurrences(of: pattern, with: replacement))
            precondition((try? Share.decode(invalid)) == nil)
        }
        var named = exact
        named.name = String(repeating: "🌱", count: 32)
        _ = try Share(group: named, fallback: "").link()
        named.name += "a"
        precondition((try? Share(group: named, fallback: "").link()) == nil)
        let entries = (0..<150).map { "example\($0).com" }.joined(separator: "\n")
        let large = try RuleGroupModel(name: "Large", action: "PROXY", enabled: true, suffix: true,
                                       targets: RuleGroupModel.parse(entries))
        precondition((try? Share(group: large, fallback: "").link()) == nil)
    }
}
