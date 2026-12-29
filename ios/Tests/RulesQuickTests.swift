// From the project root on Apple silicon, with the host mimo-engine archive built:
// swiftc -swift-version 5 -I engine/include ios/Core/Engine.swift ios/App/RuleQuick.swift ios/Tests/RulesQuickTests.swift target/aarch64-apple-darwin/release/libmimo_engine.a -o rules-quick-tests
import Foundation

@main
struct RulesQuickTests {
    static func main() throws {
        let rules = [
            "# ignored", "", "DOMAIN,first.test,REJECT", "DOMAIN-SUFFIX,example.org,BLOCK",
            "DOMAIN,allow.example.org,DIRECT", "DOMAIN-KEYWORD,IMG,PROXY",
            "IP-CIDR,192.0.2.128/25,REJECT", "IP-CIDR6,2001:db8:8000::/33,REJECT",
            "DOMAIN-SUFFIX,local,REJECT"
        ]
        func check(_ target: String, _ action: RuleQuick.Action, _ number: Int?) throws {
            let value = try RuleQuick.test(target, rules: rules)
            precondition(value.action == action && value.number == number)
            precondition(value.line == number.map { rules[$0 + 1] })
        }
        try check("FIRST.TEST.", .reject, 1)
        try check("example.org", .reject, 2)
        try check("allow.example.org", .reject, 2)
        try check("notexample.org", .proxy, nil)
        try check("myimg.test", .proxy, 4)
        try check("192.0.2.127", .proxy, nil)
        try check("192.0.2.128", .reject, 5)
        try check("2001:db8:7fff::1", .proxy, nil)
        try check("2001:db8:8000::1", .reject, 6)
        try check("music.local", .reject, 7)
        try check("router.home.arpa", .direct, nil)
        try check("169.254.123.12", .direct, nil)
        try check("::1", .direct, nil)
        try check("100.64.0.1", .proxy, nil)
        let named = ["DOMAIN-SUFFIX,ai.test,PROXY", "MATCH,DIRECT"]
        let member = try RuleQuick.test("chat.ai.test", rules: named)
        let other = try RuleQuick.test("unrelated.test", rules: named)
        precondition(member.action == .proxy && member.number == 1)
        precondition(other.action == .direct && other.line == "MATCH,DIRECT")
        let unreachable = try? RuleQuick.test("ai.test", rules: Array(named.reversed()))
        precondition(unreachable == nil)
        let allV4 = try RuleQuick.test("127.0.0.1", rules: ["IP-CIDR,0.0.0.0/0,PROXY"])
        precondition(allV4.action == .proxy && allV4.number == 1)
        let importList = "\u{feff}# ignore\r\nEXAMPLE.org.\r\nmusic.test\r\nMusic.Test.\nfirst.test\nlocal\n"
        let batch = try RuleQuick.batch(importList, action: .reject, suffix: true, rules: rules)
        precondition(batch.duplicates == 3 && batch.conflicts == 0)
        precondition(batch.additions == ["DOMAIN-SUFFIX,music.test,REJECT", "DOMAIN-SUFFIX,first.test,REJECT"])
        let white = try RuleQuick.batch("example.org\nallow.example.org\n例子.測試\nxn--fsqu00a.xn--g6w251d",
                                        action: .direct, suffix: true, rules: rules)
        precondition(white.duplicates == 1 && white.conflicts == 1)
        precondition(white.additions.count == 2)
        let before = try RuleQuick.test("allow.example.org", rules: white.additions + rules)
        precondition(before.action == .direct && before.number == 1)
        let after = try RuleQuick.test("allow.example.org", rules: rules + white.additions)
        precondition(after.action == .reject && after.number == 2)
        for input in ["https://example.org", "example.org:443", "example.org,PROXY", "192.0.2.1/24", "::ffff:127.0.0.1"] {
            let invalid = try? RuleQuick.test(input, rules: [])
            precondition(invalid == nil)
        }
        do {
            _ = try RuleQuick.batch("# skip\n\nexample.org\n*.example.org\nok.test",
                                    action: .proxy, suffix: false, rules: [])
            preconditionFailure("Wildcard accepted")
        } catch {
            precondition(error.localizedDescription.contains("第 4 行"))
        }
        let large = String(repeating: "a.test\n", count: 4097)
        let overflow = try? RuleQuick.batch(large, action: .direct, suffix: true, rules: [])
        precondition(overflow == nil)
        print("RulesQuickTests passed")
    }
}
