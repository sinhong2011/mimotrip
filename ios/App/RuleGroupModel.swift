import CryptoKit
import Darwin
import Foundation

/// Keep each group and its header together, including disabled groups.
enum RuleEntry: Equatable {
    case line(String)
    case group(RuleGroupModel)

    static func parse(_ text: String) -> [Self] {
        let raw: [String] = text.drop(while: { $0 == "\u{feff}" }).split(whereSeparator: \.isNewline).compactMap {
            let line = $0.trimmingCharacters(in: .whitespaces)
            return line.isEmpty ? nil : line
        }
        var output: [Self] = []
        var remaining = raw[...]
        while let first = remaining.first {
            if first.hasPrefix("#"), let result = RuleGroupModel.parsePrefix(remaining) {
                output.append(.group(result.group))
                remaining = remaining.dropFirst(result.consumed)
            } else {
                output.append(.line(first))
                remaining = remaining.dropFirst()
            }
        }
        return output
    }
}

/// Named rules stay interoperable with line-oriented clients. The engine reads only
/// active rows. A stale header can never override edits made in the plain text file.
struct RuleGroupModel: Equatable {
    enum Issue: Error, Equatable {
        case missingName, invalidName, invalidAction, empty, tooLarge, tooMany
        case invalidTarget(line: Int, position: Int)
    }

    struct Targets: Equatable {
        fileprivate let values: [String]
        let duplicates: Int
        var count: Int { values.count }
        var networks: Int { values.lazy.filter { $0.contains("/") }.count }
        var sample: ArraySlice<String> { values.prefix(4) }
    }

    var name: String
    var action: String
    var enabled: Bool
    let suffix: Bool
    let targets: [String]
    var count: Int { targets.count }
    var text: String { targets.joined(separator: "\n") }
    var rows: [String] { enabled ? conditions : [] }

    /// A portable group is separate from the on-disk header and from node links.
    /// Enabled state is local. The receiving form always starts a new group.
    struct Shared {
        enum Failure: Error { case invalid, tooLarge, invalidName }
        private static let prefix = "mimotrip://rules/v1/"
        private static let limit = 1800
        private struct Payload: Codable {
            let name: String
            let suffix: Bool
            let action: String
            let fallback: String
            let entries: [String]
        }

        let group: RuleGroupModel
        let fallback: String // The editor represents AUTO as an empty string.

        static func recognizes(_ value: String) -> Bool {
            value.prefix("mimotrip://rules".count).lowercased() == "mimotrip://rules"
        }

        private static func base64URL(_ data: Data) -> String {
            data.base64EncodedString().replacingOccurrences(of: "+", with: "-")
                .replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
        }

        private static func validName(_ name: String) -> Bool {
            (1...32).contains(name.unicodeScalars.count) && !name.contains("://") &&
                !name.contains(where: \.isNewline) && !name.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains)
        }

        func link() throws -> String {
            guard Self.validName(group.name) else { throw Failure.invalidName }
            guard ["", "DIRECT", "PROXY", "REJECT"].contains(fallback),
                  ["DIRECT", "PROXY", "REJECT"].contains(group.action) else { throw Failure.invalid }
            let payload = Payload(name: group.name, suffix: group.suffix, action: group.action,
                                  fallback: fallback.isEmpty ? "AUTO" : fallback, entries: group.targets)
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
            let link = Self.prefix + Self.base64URL(try encoder.encode(payload))
            guard link.utf8.count <= Self.limit else { throw Failure.tooLarge }
            return link
        }

        static func decode(_ link: String) throws -> Self {
            guard link.utf8.count <= limit else { throw Failure.tooLarge }
            guard link.hasPrefix(prefix) else { throw Failure.invalid }
            let encoded = String(link.dropFirst(prefix.count))
            let base64 = encoded.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
            let padding = String(repeating: "=", count: (4 - base64.utf8.count % 4) % 4)
            guard let data = Data(base64Encoded: base64 + padding), base64URL(data) == encoded,
                  !data.contains(0), let json = String(data: data, encoding: .utf8),
                  let payload = try? JSONDecoder().decode(Payload.self, from: data) else { throw Failure.invalid }

            // Foundation accepts extra or repeated keys and trailing commas.
            // All five keys are required above. Count separators outside strings
            // so an IPv6 address or a quote in the name cannot affect the count.
            let structure = json.replacingOccurrences(of: #""(?:[^"\\]|\\.)*""#, with: "\"\"", options: .regularExpression)
                .filter { !$0.isWhitespace }
            guard structure.filter({ $0 == ":" }).count == 5,
                  !structure.contains(",}"), !structure.contains(",]"),
                  validName(payload.name),
                  ["AUTO", "DIRECT", "PROXY", "REJECT"].contains(payload.fallback),
                  !payload.entries.isEmpty else { throw Failure.invalid }

            // Each value must be a single target. Do not interpret comments,
            // pasted lists or rule syntax embedded inside a JSON entry.
            var seen = Set<String>(), values = [String]()
            for entry in payload.entries {
                guard let value = RuleGroupModel.normalized(entry) else { throw Failure.invalid }
                if seen.insert(value).inserted { values.append(value) }
            }
            let targets = Targets(values: values, duplicates: payload.entries.count - values.count)
            guard let model = try? RuleGroupModel(name: payload.name, action: payload.action, enabled: true,
                                                  suffix: payload.suffix, targets: targets) else { throw Failure.invalid }
            return Self(group: model, fallback: payload.fallback == "AUTO" ? "" : payload.fallback)
        }
    }

    static let byteLimit = 128 * 1024
    private static let start = "# MimoTrip-Group-v1 "
    private static let end = "# /MimoTrip-Group-v1"

    init(name: String, action: String, enabled: Bool, suffix: Bool, targets: Targets) throws {
        let title = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !title.isEmpty else { throw Issue.missingName }
        guard title.count <= 80, title.utf8.count <= 512,
              !title.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains)
        else { throw Issue.invalidName }
        guard ["PROXY", "DIRECT", "REJECT"].contains(action) else { throw Issue.invalidAction }
        self.name = title
        self.action = action
        self.enabled = enabled
        self.suffix = suffix
        self.targets = targets.values
        guard source.utf8.count <= Self.byteLimit else { throw Issue.tooLarge }
    }

    static func parse(_ input: String) throws -> Targets {
        guard input.utf8.count <= byteLimit else { throw Issue.tooLarge }
        var seen = Set<String>(), values: [String] = []
        var duplicates = 0
        let lines = input.drop(while: { $0 == "\u{feff}" })
            .split(omittingEmptySubsequences: false, whereSeparator: \.isNewline)
        for (index, line) in lines.enumerated() {
            var content = line.prefix { $0 != "#" }.trimmingCharacters(in: .whitespaces)
            // A copied Markdown list can end a line with a comma and a hard break.
            if content.hasSuffix(",\\") || content.hasSuffix("，\\") { content.removeLast() }
            let fields = content.split(omittingEmptySubsequences: false) { $0 == "," || $0 == "，" }
            for (position, item) in fields.enumerated() {
                let token = item.trimmingCharacters(in: .whitespaces)
                guard !token.isEmpty else { continue }
                guard let value = normalized(token) else {
                    throw Issue.invalidTarget(line: index + 1, position: position + 1)
                }
                if !seen.insert(value).inserted { duplicates += 1; continue }
                guard values.count < 4096 else { throw Issue.tooMany }
                values.append(value)
            }
        }
        guard !values.isEmpty else { throw Issue.empty }
        return Targets(values: values, duplicates: duplicates)
    }

    init(name: String, action: String, enabled: Bool, suffix: Bool, entries: [String]) throws {
        let parsed = try Self.parse(entries.joined(separator: "\n"))
        guard parsed.count == entries.count else { throw Issue.invalidTarget(line: 1, position: 1) }
        try self.init(name: name, action: action, enabled: enabled, suffix: suffix, targets: parsed)
    }

    private static func normalized(_ token: String) -> String? {
        guard token.utf8.count <= 1024, !token.utf8.contains(0), !token.contains("%") else { return nil }
        let fields = token.split(separator: "/", omittingEmptySubsequences: false)
        guard fields.count == 1 || fields.count == 2 else { return nil }
        let host = String(fields[0])
        let isV6 = host.contains(":")
        let family = isV6 ? AF_INET6 : AF_INET
        var bytes = [UInt8](repeating: 0, count: isV6 ? 16 : 4)
        if inet_pton(family, host, &bytes) == 1 {
            let width = bytes.count * 8
            let prefix = fields.count == 2 ? String(fields[1]) : String(width)
            guard let bits = Int(prefix), (0...width).contains(bits), String(bits) == prefix else { return nil }
            if isV6 && bytes.prefix(10).allSatisfy({ $0 == 0 }) && bytes[10] == 255 && bytes[11] == 255 {
                return nil
            }
            // Don't silently widen a host rule to the containing network.
            for bit in bits..<width where bytes[bit / 8] & (0x80 >> (bit % 8)) != 0 { return nil }
            var buffer = [CChar](repeating: 0, count: Int(INET6_ADDRSTRLEN))
            guard inet_ntop(family, &bytes, &buffer, socklen_t(INET6_ADDRSTRLEN)) != nil else { return nil }
            return String(cString: buffer) + "/" + prefix
        }
        guard fields.count == 1, !isV6, !host.isEmpty,
              host.rangeOfCharacter(from: .whitespacesAndNewlines.union(.controlCharacters)) == nil,
              !host.contains(where: { "/\\@%?#[]".contains($0) }) else { return nil }
        var domain = host.lowercased()
        if !domain.utf8.allSatisfy({ $0 < 128 }) {
            // Foundation formats internationalized hosts as ASCII, without a DNS lookup.
            guard let ascii = URL(string: "https://" + domain)?.host else { return nil }
            domain = ascii.lowercased()
        }
        if domain.last == "." { domain.removeLast() }
        let labels = domain.split(separator: ".", omittingEmptySubsequences: false)
        guard domain.utf8.count <= 253, let last = labels.last,
              !last.allSatisfy(\.isNumber),
              !(last.hasPrefix("0x") && last.dropFirst(2).allSatisfy(\.isHexDigit)),
              labels.allSatisfy({ part in
                  (1...63).contains(part.utf8.count) && part.first != "-" && part.last != "-" &&
                  part.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") }
              }) else { return nil }
        return domain
    }

    private var conditions: [String] {
        targets.map { target in
            let kind = target.contains("/") ? (target.contains(":") ? "IP-CIDR6" : "IP-CIDR")
                : (suffix ? "DOMAIN-SUFFIX" : "DOMAIN")
            return "\(kind),\(target),\(action)"
        }
    }

    // Keep a short checksum instead of duplicating the whole list inside a header.
    // This detects out-of-band edits, not the identity of the file's author.
    private struct Header: Codable {
        let name: String
        let action: String
        let enabled: Bool
        let suffix: Bool
        let count: Int
        let digest: Data
    }

    private var body: String {
        let lines = conditions
        return (enabled ? lines : lines.map { "# " + $0 }).joined(separator: "\n")
    }

    var source: String {
        let content = body
        let header = Header(name: name, action: action, enabled: enabled, suffix: suffix, count: count,
                            digest: Data(SHA256.hash(data: Data(content.utf8))))
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        guard let encoded = try? encoder.encode(header) else { return content }
        return [Self.start + encoded.base64EncodedString(), content, Self.end].joined(separator: "\n")
    }

    static func parsePrefix(_ lines: ArraySlice<String>) -> (group: Self, consumed: Int)? {
        guard let first = lines.first, first.hasPrefix(start), first.utf8.count <= 8192,
              let data = Data(base64Encoded: String(first.dropFirst(start.count))),
              let header = try? JSONDecoder().decode(Header.self, from: data),
              (1...4096).contains(header.count), lines.count >= header.count + 2,
              lines[lines.startIndex + header.count + 1] == end else { return nil }
        let linesToRead = lines.dropFirst().prefix(header.count)
        var targets = [String]()
        var size = first.utf8.count + end.utf8.count + 1
        for line in linesToRead {
            size += line.utf8.count + 1
            guard size <= byteLimit else { return nil }
            let fields = line.split(separator: ",", omittingEmptySubsequences: false)
            guard fields.count == 3 else { return nil }
            targets.append(String(fields[1]))
        }
        let content = linesToRead.joined(separator: "\n")
        guard header.digest == Data(SHA256.hash(data: Data(content.utf8))),
              let parsed = try? parse(targets.joined(separator: "\n")),
              let group = try? Self(name: header.name, action: header.action,
                                    enabled: header.enabled, suffix: header.suffix, targets: parsed),
              group.count == header.count, group.body == content else { return nil }
        return (group, header.count + 2)
    }
}
