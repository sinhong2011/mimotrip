import Foundation

@main
struct ConfigTransferTests {
    static func main() throws {
        func demo(_ name: String) throws -> ProxyNode {
            var form = ManualNodeForm()
            form.name = name
            form.host = name + ".example.test"
            form.credential = UUID().uuidString
            return try ProfileParser.create(form)
        }

        let first = try demo("north")
        let second = try demo("south")
        let source = "https://north.example.test/list"
        let other = "https://south.example.test/list"
        var sender = Library()
        sender.url = source
        sender.nodes = [first, second]
        sender.additionalFeeds = [.init(url: other, nodes: [second.id])]
        sender.selected = second.id
        sender.mode = .rule
        sender.preferred = .xray
        let group = try RuleGroupModel(name: "Design", action: "PROXY", enabled: true, suffix: true,
                                       entries: ["design.example.test", "192.0.2.0/24"])
        let disabled = try RuleGroupModel(name: "Off", action: "REJECT", enabled: false, suffix: false,
                                          entries: ["disabled.example.test"])
        let rows = (0..<100).map { _ in "DOMAIN,\(UUID().uuidString.lowercased()).example.test,DIRECT" }
        sender.rules = (["DOMAIN,local.example.test,DIRECT", group.source] + rows + [disabled.source, "MATCH,DIRECT"])
            .joined(separator: "\n")
        let config = ConfigTransfer(library: sender)
        let passphrase = String(repeating: "頁", count: 10) + " "
        // A node-level share must not export the entire subscription or active preferences.
        let singleton = ConfigTransfer(node: second)
        precondition(singleton.all == [.node(0)])
        let singlePages = try singleton.seal(singleton.all, password: passphrase)
        let single = try ConfigFrames.collect(singlePages.joined(separator: "\n")).open(password: passphrase)
        precondition(single.nodes.map(\.link) == [second.link] && single.subscriptions.isEmpty)
        precondition(single.preferences.isEmpty && single.routing.isEmpty)
        let pages = try config.seal(config.all, password: passphrase)
        precondition(pages.count > 1 && pages.allSatisfy(ConfigFrames.recognizes))
        let partial = try ConfigFrames.collect(pages.last!)
        precondition(!partial.complete)
        let batch = try ConfigFrames.collect(pages.reversed().joined(separator: "\n"), after: partial.frames)
        precondition(batch.complete && batch.frames == pages)
        do { _ = try batch.open(password: String(passphrase.dropLast())); fatalError() }
        catch is EngineBridge.Failure {}
        let opened = try batch.open(password: passphrase)
        let received = try opened.merging(opened.all, into: Library())
        precondition(received.rules == sender.rules && received.mode == .rule && received.preferred == .xray)
        precondition(received.nodes.map(\.name) == ["north", "south"] && received.current?.name == "south")
        precondition(received.subscriptions == [source, other])
        precondition(opened.duplicates(in: received) == opened.all)
        do { _ = try opened.merging(opened.all, into: received); fatalError() } catch InputError.duplicate {}

        let subset: Set<ConfigItem> = [.node(1), .subscription(0), .selected, .routing(1)]
        let json = try JSONSerialization.data(withJSONObject: config.payload(subset), options: .withoutEscapingSlashes)
        let text = String(decoding: json, as: UTF8.self)
        precondition(!text.contains(other) && !text.contains(first.link))
        let filtered = try ConfigTransfer(data: json)
        precondition(filtered.selected == 0 && filtered.nodes.count == 1 && filtered.routing == [.group(group)])
        let local = try demo("local")
        var original = Library()
        original.nodes = [local]
        original.selected = local.id
        original.favorites = [local.id]
        original.rules = "# keep\nDOMAIN,private.example.test,REJECT\nMATCH,REJECT"
        let added = try opened.merging(subset.subtracting([.selected]), into: original)
        precondition(added.nodes.map(\.name) == ["local", "south"] && added.current == local)
        precondition(added.rules == "# keep\nDOMAIN,private.example.test,REJECT\n" + group.source + "\nMATCH,REJECT")
        precondition(added.subscriptions == [source] && added.localEdits == Set(added.nodes.map(\.id)))

        // Separate provider ownership and manual records survive vault coding.
        var restored = try JSONDecoder().decode(Library.self, from: JSONEncoder().encode(received))
        let replace = try SubscriptionChange(prior: restored, nodes: [local], url: other, info: nil)
        precondition(replace.removed.map(\.name) == ["south"])
        try replace.apply(to: &restored)
        precondition(restored.source(for: local.id) == other && restored.subscriptions == [source, other])
        let update = try SubscriptionChange(prior: restored, nodes: [second], url: source, info: nil)
        try update.apply(to: &restored)
        precondition(Set(restored.nodes.map(\.name)) == ["local", "south"])
        precondition(restored.source(for: local.id) == other)
        let edited = try demo("custom")
        try restored.edit(local, source: source, to: edited)
        let keep = try SubscriptionChange(prior: restored, nodes: [first], url: other, info: nil)
        try keep.apply(to: &restored)
        precondition(Set(restored.nodes.map(\.name)) == ["custom", "north", "south"])
        precondition(restored.source(for: local.id) == nil)

        var conflict = original
        conflict.rules = "DOMAIN,local.example.test,REJECT\nMATCH,DIRECT"
        do { _ = try opened.merging([.routing(0), .node(1)], into: conflict); fatalError() }
        catch is EngineBridge.Failure {}
        precondition(conflict.nodes == [local])
        print("ConfigTransferTests passed")
    }
}
