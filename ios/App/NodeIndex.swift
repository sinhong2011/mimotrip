import Foundation

enum Route: String, Codable, CaseIterable, Identifiable {
    case rule, proxy, direct
    var id: String { rawValue }
    var title: String { switch self { case .rule: MLS("規則"); case .proxy: MLS("全域"); case .direct: MLS("直連") } }
    var icon: String { switch self { case .rule: "arrow.triangle.branch"; case .proxy: "globe"; case .direct: "arrow.forward" } }
}

struct Library: Codable {
    var preferred: Choice?
    var smartGroups: [SmartGroup]?
    var selectedGroup: UUID?
    var activeGroup: SmartGroup? { smartGroups?.first { $0.id == selectedGroup } }
    var favorites: Set<UUID>?
    var recent: [UUID]?
    var subscriptionInfo: SubscriptionInfo?
    // Only populated for local edits alongside a subscription. Old Keychain
    // records decode with no pinned nodes, just like a fresh subscription.
    var localEdits: Set<UUID>?
    var nodes: [ProxyNode] = []
    var selected: UUID?
    var mode: Route = .proxy
    var rules = ""
    var url: String?
    // Older vaults store a single source. It still owns unpinned nodes
    // unless they belong to one of the additional feeds.
    struct Feed: Codable {
        let url: String
        var nodes = Set<UUID>()
        var info: SubscriptionInfo?
    }
    var additionalFeeds: [Feed]?
    var subscriptions: [String] { [url].compactMap { $0 } + (additionalFeeds ?? []).map(\.url) }
    func source(for id: UUID) -> String? {
        if localEdits?.contains(id) == true { return nil }
        return additionalFeeds?.first { $0.nodes.contains(id) }?.url ?? url
    }
    var current: ProxyNode? { nodes.first { $0.id == selected } ?? nodes.first }

    // Changes to other nodes are safe while the tunnel uses the original snapshot.
    // Check the whole selected node, not just its UUID (edits retain the UUID).
    func preservesConnection(of prior: Library) -> Bool {
        current == prior.current && mode == prior.mode && rules == prior.rules &&
            (preferred ?? .auto) == (prior.preferred ?? .auto)
    }
}

enum InputError: Error { case storage, invalid, oversized, tooMany, duplicate }

struct SubscriptionInfo: Codable {
    let fetched:Date
    let uploaded, downloaded, total: UInt64?
    let expires:Date?
    let hours:Int?
    var remaining: UInt64? {
        guard let total, total > 0, let uploaded, let downloaded else {return nil}
        let (used, overflow) = downloaded.addingReportingOverflow(uploaded)
        return overflow || used >= total ? 0 : total-used
    }
    init(userInfo:String?,interval:String?,now:Date = Date()) {
        let fields = (userInfo ?? "").prefix(1024).split(separator:";")
        var values:[String:UInt64] = [:]
        for field in fields {
            let pair = field.split(separator:"=",maxSplits:1).map { $0.trimmingCharacters(in:.whitespaces) }
            if pair.count == 2, let value = UInt64(pair[1]) { values[pair[0].lowercased()] = value }
        }
        uploaded = values["upload"]
        downloaded = values["download"]
        total = values["total"]
        if let seconds = values["expire"], (1...253402300799).contains(seconds) {
            expires = Date(timeIntervalSince1970:Double(seconds))
        } else { expires = nil }
        hours = Int((interval ?? "").trimmingCharacters(in:.whitespaces)).flatMap { (1...8760).contains($0) ? $0 : nil }
        fetched = now
    }
}

extension Library {
    mutating func edit(_ original: ProxyNode, source: String?, to update: ProxyNode) throws {
        guard source == url, let index = nodes.firstIndex(of: original) else { throw InputError.invalid }
        guard !nodes.contains(where: { $0.id != original.id && $0.link == update.link }) else {
            throw InputError.duplicate
        }
        let edited = ProxyNode(id: original.id, name: update.name, host: update.host, port: update.port,
                               kind: update.kind, transport: update.transport,
                               security: update.security, link: update.link)
        guard edited != original else { throw InputError.invalid }
        nodes[index] = edited
        if source != nil {
            if localEdits == nil { localEdits = [] }
            localEdits?.insert(original.id)
            if let index = additionalFeeds?.firstIndex(where: { $0.nodes.contains(original.id) }) {
                additionalFeeds?[index].nodes.remove(original.id)
            }
        }
    }

    mutating func replace(_ incoming:[ProxyNode],source:String?,details:SubscriptionInfo?,append:Bool) throws {
        // Keep identities only when the normalized connection data still match.
        guard !incoming.isEmpty, !append || (source == nil && url == nil) else {throw InputError.invalid}
        var known:[String:UUID] = [:]
        for n in nodes where known[n.link] == nil { known[n.link] = n.id }
        // A refresh of the same subscription must neither overwrite a local
        // alias nor drop a manually changed endpoint. Keep exactly one row per
        // normalized outbound. An explicit source replacement resets this set.
        var pinned: [String:ProxyNode] = [:]
        if source != nil, source == url, let localEdits {
            for node in nodes where localEdits.contains(node.id) { pinned[node.link] = node }
        }
        var seen = Set<String>()
        var reservedIDs = Set(nodes.map(\.id))
        var output = [ProxyNode]()
        for record in (append ? nodes+incoming : incoming) where seen.insert(record.link).inserted {
            let node = pinned[record.link] ?? record
            let retained = known[node.link] ?? (reservedIDs.insert(node.id).inserted ? node.id : UUID())
            output.append(ProxyNode(id:retained,name:node.name,host:node.host,port:node.port,
                                    kind:node.kind,transport:node.transport,security:node.security,link:node.link))
        }
        if !pinned.isEmpty {
            for node in nodes where pinned[node.link] != nil && seen.insert(node.link).inserted {
                output.append(node)
            }
        }
        guard output.count <= 512 else {throw InputError.tooMany}
        if append, output.count == nodes.count { throw InputError.duplicate }
        let ids = Set(output.map(\.id))
        let previous = current?.id
        selected = previous.flatMap { ids.contains($0) ? $0 : nil } ?? output.first?.id
        if !append && source != url { selectedGroup = nil }
        nodes = output
        additionalFeeds = nil
        localEdits = pinned.isEmpty ? nil : Set(pinned.values.map(\.id))
        url = source
        subscriptionInfo = details
        favorites = favorites?.intersection(ids)
        recent = recent?.filter(ids.contains)
    }

    // Run the normal identity/duplicate reconciliation with every other
    // provider temporarily pinned. Restore their ownership on the new list.
    mutating func refresh(_ incoming: [ProxyNode], from address: String, info: SubscriptionInfo?) throws {
        guard subscriptions.contains(address) else { throw InputError.invalid }
        guard var feeds = additionalFeeds, !feeds.isEmpty else {
            return try replace(incoming, source: address, details: info, append: false)
        }
        let protected = nodes.filter { source(for: $0.id) != address }
        let keep = Set(protected.map(\.id))
        var next = self
        next.localEdits = keep
        next.url = address
        try next.replace(incoming, source: address, details: info, append: false)
        if let index = feeds.firstIndex(where: { $0.url == address }) {
            feeds[index].nodes = Set(next.nodes.map(\.id)).subtracting(keep)
            feeds[index].info = info
            next.subscriptionInfo = subscriptionInfo
        }
        next.url = url
        next.localEdits = localEdits
        next.additionalFeeds = feeds
        self = next
    }

    mutating func remember(_ id:UUID) {
        recent = [id] + (recent ?? []).filter { $0 != id }.prefix(11)
    }

    mutating func star(_ id:UUID) {
        var set = favorites ?? []
        if !set.insert(id).inserted { set.remove(id) }
        favorites = set
    }
}

// Preview and commit the very same normalized snapshot. Never re-download a
// subscription between showing its contents and accepting a replacement.
struct ImportDraft {
    let nodes: [ProxyNode]
    let url: String?
    let info: SubscriptionInfo?
    let duplicates: Int
    let added: Int
    private let expectedNodes: [ProxyNode]
    private let originalSource: String?
    enum Action: Equatable { case addOnly, selectSingle, replace }

    init(prior: Library, incoming: [ProxyNode], source: String?, details: SubscriptionInfo?,
         manual: Bool = false) throws {
        guard !manual || (source == nil && incoming.count == 1 && details == nil) else { throw InputError.invalid }
        var candidate = prior
        try candidate.replace(incoming, source: source, details: details, append: false)
        nodes = candidate.nodes
        url = source
        info = details
        duplicates = incoming.count - Set(incoming.map(\.link)).count
        expectedNodes = prior.nodes
        originalSource = prior.url
        let old = Set(expectedNodes.map(\.id))
        added = nodes.filter { !old.contains($0.id) }.count
        if manual && added == 0 { throw InputError.duplicate }
        if manual && prior.nodes.count >= 512 { throw InputError.tooMany }
    }

    // A subscription with one entry is still a feed. Only standalone endpoints
    // get the quick selection action and may be pinned beside a subscription.
    var single: ProxyNode? { url == nil && nodes.count == 1 ? nodes.first : nil }
    var existing: ProxyNode? {
        guard let single, added == 0 else { return nil }
        return expectedNodes.first { $0.id == single.id }
    }
    var canAppend: Bool {
        (!expectedNodes.isEmpty || originalSource != nil) && (originalSource == nil || single != nil) && url == nil &&
        added > 0 && expectedNodes.count + added <= 512
    }

    // Resolve the user's choice atomically against the reviewed snapshot. Even
    // if a tunnel starts while the preview is open, it never changes endpoint.
    func applying(_ action: Action, to prior: Library, active: Bool) throws -> Library {
        guard prior.nodes == expectedNodes, prior.url == originalSource,
              !active || action == .addOnly else { throw InputError.invalid }
        var next = prior
        switch action {
        case .addOnly:
            try apply(to: &next, append: true)
        case .replace:
            guard existing == nil else { throw InputError.duplicate }
            try apply(to: &next, append: false)
        case .selectSingle:
            guard let single else { throw InputError.invalid }
            if existing == nil {
                guard prior.nodes.count < 512 else { throw InputError.tooMany }
                try apply(to: &next, append: !prior.nodes.isEmpty || originalSource != nil)
            }
            guard next.nodes.contains(where: { $0.id == single.id && $0.link == single.link }) else {
                throw InputError.invalid
            }
            next.selected = single.id
            next.remember(single.id)
        }
        guard !active || next.preservesConnection(of: prior) else { throw InputError.invalid }
        return next
    }

    func apply(to library: inout Library, append: Bool) throws {
        guard library.nodes == expectedNodes, library.url == originalSource,
              !append || canAppend else { throw InputError.invalid }
        // Local pins survive provider refreshes without losing other feeds or their ownership.
        if append, originalSource != nil, let node = single {
            library.nodes.append(node)
            library.localEdits = (library.localEdits ?? []).union([node.id])
            if expectedNodes.isEmpty { library.selected = node.id }
            return
        }
        try library.replace(nodes, source: url, details: info, append: append)
    }
}

struct SubscriptionChange: Identifiable {
    let id = UUID()
    let url: String
    private let expectedNodes:[ProxyNode]
    private let expectedSources: [String]
    private let incoming: [ProxyNode]
    let nodes:[ProxyNode]
    let info:SubscriptionInfo?
    let added,removed:[ProxyNode]
    let lostFavorites:Int
    let losesSelection:Bool
    init(prior:Library,nodes:[ProxyNode],url:String,info:SubscriptionInfo?) throws {
        var next = prior
        try next.refresh(nodes, from: url, info: info)
        self.incoming = nodes
        expectedSources = prior.subscriptions
        self.url = url
        expectedNodes = prior.nodes
        self.nodes = next.nodes
        self.info = info
        let old = Set(expectedNodes.map(\.id))
        let valid = Set(next.nodes.map(\.id))
        added = next.nodes.filter{!old.contains($0.id)}
        removed = prior.nodes.filter{!valid.contains($0.id)}
        lostFavorites = prior.favorites?.subtracting(valid).count ?? 0
        losesSelection = prior.current.map{ !valid.contains($0.id) } ?? false
    }
    func apply(to library:inout Library) throws {
        guard library.subscriptions == expectedSources, library.nodes == expectedNodes else {throw InputError.invalid}
        try library.refresh(incoming, from: url, info: info)
    }
}
