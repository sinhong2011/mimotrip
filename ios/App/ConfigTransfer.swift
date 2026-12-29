import Foundation

/// Only opaque, authenticated frames cross the device boundary. The Rust
/// engine owns the wire format, cryptography, size limits and validation.
struct ConfigFrames {
    let frames: [String]
    let count: Int
    var complete: Bool { frames.count == count }
    static func recognizes(_ text: String) -> Bool {
        text.prefix("mimotrip://config".count).lowercased() == "mimotrip://config"
    }

    static func collect(_ text: String, after previous: [String] = []) throws -> Self {
        let lines = text.split(whereSeparator: \.isWhitespace).map(String.init)
        guard !lines.isEmpty, lines.count <= 256 else { throw InputError.invalid }
        let reply = try EngineBridge.command(["op": "config_collect", "frames": previous + lines])
        guard let frames = reply["frames"] as? [String], let count = reply["count"] as? Int,
              !frames.isEmpty, frames.count <= count, reply["complete"] as? Bool == (frames.count == count)
        else { throw InputError.invalid }
        return Self(frames: frames, count: count)
    }

    func open(password: String) throws -> ConfigTransfer {
        guard complete else { throw InputError.invalid }
        let reply = try EngineBridge.command(["op": "config_open", "frames": frames, "password": password])
        guard let config = reply["config"] as? EngineBridge.Object else { throw InputError.invalid }
        var data = try JSONSerialization.data(withJSONObject: config)
        defer { data.resetBytes(in: 0..<data.count) }
        return try ConfigTransfer(data: data)
    }
}

enum ConfigItem: Hashable {
    case node(Int), subscription(Int), routing(Int)
    case fallback, mode, engine, selected
}

struct ConfigTransfer {
    private struct Payload: Decodable {
        struct Node: Decodable {
            let name, link: String
            let source: String?
        }
        struct Group: Decodable {
            let name, action: String
            let enabled, suffix: Bool
            let entries: [String]
        }
        let nodes: [Node]
        let subscriptions: [String]
        let groups: [Group]
        let rules: [String]
        let order: [Int]?
        let fallback, engine: String?
        let selected, mode: Int?
    }

    let nodes: [ProxyNode]
    let subscriptions: [String]
    let routing: [RuleEntry]
    let fallback: String?
    let mode: Route?
    let engine: Choice?
    let selected: Int?
    private let sources: [String?]
    private static let modes: [Route] = [.proxy, .rule, .direct]

    // A row share must never include its source URL, other nodes or routing preferences.
    init(node: ProxyNode) {
        nodes = [node]
        sources = [nil]
        subscriptions = []
        routing = []
        selected = nil
        engine = nil
        mode = nil
        fallback = nil
    }

    init(library: Library) {
        nodes = library.nodes
        sources = library.nodes.map { library.source(for: $0.id) }
        subscriptions = library.subscriptions
        routing = RuleEntry.parse(library.rules).filter {
            if case .line(let line) = $0 { return !line.hasPrefix("#") && !RuleFile.Summary.isFallback(line) }
            return true
        }
        switch RuleFile.Summary(library.rules).fallback {
        case .automatic: fallback = "AUTO"
        case .direct: fallback = "DIRECT"
        case .proxy: fallback = "PROXY"
        case .block: fallback = "REJECT"
        case .invalid: fallback = nil
        }
        mode = library.mode
        engine = library.preferred ?? .auto
        selected = library.nodes.firstIndex { $0.id == library.current?.id }
    }

    init(data: Data) throws {
        let value = try JSONDecoder().decode(Payload.self, from: data)
        nodes = try value.nodes.map { input in
            let records = try ProfileParser.parse(input.link)
            guard records.count == 1, let node = records.first else { throw InputError.invalid }
            return ProxyNode(id: node.id, name: input.name, host: node.host, port: node.port,
                             kind: node.kind, transport: node.transport, security: node.security, link: node.link)
        }
        sources = value.nodes.map(\.source)
        subscriptions = value.subscriptions
        let groups = try value.groups.map {
            try RuleGroupModel(name: $0.name, action: $0.action, enabled: $0.enabled, suffix: $0.suffix, entries: $0.entries)
        }
        // Nonnegative indices refer to standalone rules. -1 is group 0.
        let indices = Array(value.rules.indices) + groups.indices.map { -1 - $0 }
        let order = value.order ?? indices
        guard order.count == indices.count, Set(order) == Set(indices) else { throw InputError.invalid }
        routing = order.map { $0 < 0 ? .group(groups[-1 - $0]) : .line(value.rules[$0]) }
        fallback = value.fallback
        mode = value.mode.flatMap { Self.modes.indices.contains($0) ? Self.modes[$0] : nil }
        engine = value.engine.flatMap(Choice.init(rawValue:))
        selected = value.selected.flatMap { value.nodes.indices.contains($0) ? $0 : nil }
    }

    var preferences: [ConfigItem] {
        var items = [ConfigItem]()
        if fallback != nil { items.append(.fallback) }
        if mode != nil { items.append(.mode) }
        if engine != nil { items.append(.engine) }
        if selected != nil { items.append(.selected) }
        return items
    }

    var all: Set<ConfigItem> {
        Set(nodes.indices.map(ConfigItem.node) + subscriptions.indices.map(ConfigItem.subscription)
            + routing.indices.map(ConfigItem.routing) + preferences)
    }

    // Passwords, links and URL tokens are never used as SwiftUI identifiers.
    func duplicates(in library: Library) -> Set<ConfigItem> {
        var duplicates = Set<ConfigItem>()
        var urls = Set(library.subscriptions)
        var links = Set(library.nodes.map { node -> String in
            if node.link.first == "{" { return node.link }
            return (try? ProfileParser.parse(node.link).first?.link) ?? node.link
        })
        for i in nodes.indices where !links.insert(nodes[i].link).inserted { duplicates.insert(.node(i)) }
        for i in subscriptions.indices where !urls.insert(subscriptions[i]).inserted { duplicates.insert(.subscription(i)) }
        let current = ConfigTransfer(library: library)
        var lines = Set(current.routing.map(\.source))
        for i in routing.indices where !lines.insert(routing[i].source).inserted { duplicates.insert(.routing(i)) }
        if let fallback, fallback == current.fallback { duplicates.insert(.fallback) }
        if let mode, mode == current.mode { duplicates.insert(.mode) }
        if let engine, engine == current.engine { duplicates.insert(.engine) }
        if let selected, duplicates.contains(.node(selected)) { duplicates.insert(.selected) }
        return duplicates
    }

    private func addresses(_ choices: Set<ConfigItem>) -> [String] {
        subscriptions.indices.filter { choices.contains(.subscription($0)) }.map { subscriptions[$0] }
    }

    func payload(_ choices: Set<ConfigItem>) -> EngineBridge.Object {
        let urls = addresses(choices)
        var records = [EngineBridge.Object](), groups = [EngineBridge.Object]()
        var order = [Int](), rules = [String]()
        var result: EngineBridge.Object = ["subscriptions": urls, "fallback": NSNull()]
        for i in nodes.indices where choices.contains(.node(i)) {
            var node: EngineBridge.Object = ["link": nodes[i].link, "name": nodes[i].name]
            if let source = sources[i], urls.contains(source) { node["source"] = source }
            if choices.contains(.selected), selected == i { result["selected"] = records.count }
            records.append(node)
        }
        for i in routing.indices where choices.contains(.routing(i)) {
            switch routing[i] {
            case .group(let group):
                order.append(-1 - groups.count)
                groups.append(["name": group.name, "enabled": group.enabled, "action": group.action,
                               "suffix": group.suffix, "entries": group.targets])
            case .line(let line):
                order.append(rules.count)
                rules.append(line)
            }
        }
        result["nodes"] = records
        result["groups"] = groups
        result["rules"] = rules
        result["order"] = order
        if choices.contains(.fallback), let fallback { result["fallback"] = fallback }
        if choices.contains(.mode), let mode { result["mode"] = Self.modes.firstIndex(of: mode) }
        if choices.contains(.engine), let engine { result["engine"] = engine.rawValue }
        return result
    }

    func seal(_ choices: Set<ConfigItem>, password: String) throws -> [String] {
        let reply = try EngineBridge.command(["op": "config_seal", "password": password, "config": payload(choices)])
        guard let frames = reply["frames"] as? [String], !frames.isEmpty else { throw InputError.invalid }
        return frames
    }

    /// Build a complete new value before the main actor checks the library
    /// revision. No intermediate writes, requests to providers or VPN starts.
    func merging(_ selection: Set<ConfigItem>, into prior: Library) throws -> Library {
        let choices = selection.subtracting(duplicates(in: prior))
        var next = prior
        let urls = addresses(choices)
        for url in urls {
            if next.url == nil {
                next.url = url
                if !next.nodes.isEmpty { next.localEdits = Set(next.nodes.map(\.id)) }
            } else {
                if next.additionalFeeds == nil { next.additionalFeeds = [] }
                next.additionalFeeds?.append(.init(url: url))
            }
        }
        for i in nodes.indices where choices.contains(.node(i)) {
            let node = nodes[i]
            next.nodes.append(node)
            if next.url != nil {
                if let source = sources[i], urls.contains(source) || prior.subscriptions.contains(source) {
                    if let index = next.additionalFeeds?.firstIndex(where: { $0.url == source }) {
                        next.additionalFeeds?[index].nodes.insert(node.id)
                    }
                } else {
                    if next.localEdits == nil { next.localEdits = [] }
                    next.localEdits?.insert(node.id)
                }
            }
            if next.selected == nil && prior.current == nil || (choices.contains(.selected) && selected == i) {
                next.selected = node.id
            }
        }
        guard next.nodes.count <= 512 else { throw InputError.tooMany }
        let incoming = routing.indices.filter { choices.contains(.routing($0)) }.map { routing[$0] }
        if !incoming.isEmpty || choices.contains(.fallback) {
            next.rules = try Self.mergeRules(incoming, into: next.rules,
                                             fallback: choices.contains(.fallback) ? fallback : nil)
        }
        if choices.contains(.mode), let mode { next.mode = mode }
        if choices.contains(.engine), let engine { next.preferred = engine }
        guard next.nodes != prior.nodes || next.subscriptions != prior.subscriptions || next.rules != prior.rules ||
              next.mode != prior.mode || next.preferred != prior.preferred else { throw InputError.duplicate }
        return next
    }

    private static func mergeRules(_ items: [RuleEntry], into existing: String, fallback: String?) throws -> String {
        var original = existing.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline).map(String.init)
        let end = original.firstIndex(where: RuleFile.Summary.isFallback)
        let oldFallback = end.map { original.remove(at: $0) }
        if original == [""] { original = [] }
        let active = items.flatMap { item -> [String] in
            switch item {
            case .line(let line): return [line]
            case .group(let group): return group.rows
            }
        }
        var accepted = Set<String>()
        if !active.isEmpty {
            // Rust canonicalizes comparisons (including CIDRs, aliases and
            // case), rejects conflicts and returns just one copy of each row.
            let request: EngineBridge.Object = ["op": "merge_rules", "existing": original.joined(separator: "\n"),
                                                "input": active.joined(separator: "\n")]
            guard let merged = try EngineBridge.command(request)["rules"] as? String else { throw InputError.invalid }
            let old = RuleFile.Summary(existing).count
            let rows = merged.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }
                .filter { !$0.isEmpty && !$0.hasPrefix("#") }
            accepted = Set(rows.dropFirst(old))
        }
        for item in items {
            switch item {
            case .line(let line):
                if accepted.remove(line) != nil { original.append(line) }
            case .group(let group) where group.enabled:
                let targets = zip(group.targets, group.rows).compactMap { accepted.remove($1) == nil ? nil : $0 }
                if !targets.isEmpty {
                    original.append(try RuleGroupModel(name: group.name, action: group.action, enabled: true,
                                                       suffix: group.suffix, entries: targets).source)
                }
            case .group(let group):
                original.append(group.source)
            }
        }
        if let fallback {
            if fallback != "AUTO" { original.append("MATCH," + fallback) }
        } else if let oldFallback { original.append(oldFallback) }
        let result = original.joined(separator: "\n")
        guard result.utf8.count <= RuleFile.limit else { throw InputError.oversized }
        _ = try EngineBridge.command(["op": "validate", "input": result])
        return result
    }
}

private extension RuleEntry {
    var source: String {
        switch self {
        case .line(let text): return text
        case .group(let group): return group.source
        }
    }
}
