import SwiftUI
import Network
import NetworkExtension
import Security
import UIKit

enum Vault {
    static var query: [String: Any] {
        var service = (Bundle.main.bundleIdentifier ?? "org.example.mimotrip.proxy") + ".library"
        #if DEBUG && targetEnvironment(simulator)
        if ProcessInfo.processInfo.arguments.contains("--ui-fixture") { service += ".ui-fixture" }
        #endif
        return [kSecClass as String: kSecClassGenericPassword,
                kSecAttrService as String: service, kSecAttrAccount as String: "active"]
    }
    static func load() throws -> Library? {
        var q = query
        q[kSecReturnData as String] = true
        var item: CFTypeRef?
        let code = SecItemCopyMatching(q as CFDictionary, &item)
        if code == errSecItemNotFound { return nil }
        guard code == errSecSuccess, let data = item as? Data else { throw InputError.storage }
        return try JSONDecoder().decode(Library.self, from: data)
    }
    static func save(_ profile: Library) throws {
        let data = try JSONEncoder().encode(profile)
        let changes: [String: Any] = [kSecValueData as String: data,
                                       kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly]
        var result = SecItemUpdate(query as CFDictionary, changes as CFDictionary)
        if result == errSecItemNotFound {
            result = SecItemAdd(query.merging(changes) { _, b in b } as CFDictionary, nil)
        }
        guard result == errSecSuccess else { throw InputError.storage }
    }
    static func clear() throws {
        let code = SecItemDelete(query as CFDictionary)
        guard code == errSecSuccess || code == errSecItemNotFound else { throw InputError.storage }
    }
}

private final class NoRedirect: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}
private func readSource(_ input: String) async throws -> ([ProxyNode], String?, SubscriptionInfo?) {
    var text = input.trimmingCharacters(in: .whitespacesAndNewlines)
    var source: String?
    var info: SubscriptionInfo?
    let limit = 2 * 1024 * 1024
    if text.lowercased().hasPrefix("https://") {
        guard !text.contains(where: { $0.isWhitespace }), let url = URL(string: text),
              url.host != nil, url.user == nil, url.password == nil else { throw InputError.invalid }
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil
        config.httpCookieStorage = nil
        config.urlCredentialStorage = nil
        config.timeoutIntervalForResource = 16
        let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0.3.0"
        config.httpAdditionalHeaders = ["Accept": "text/plain, application/json", "User-Agent": "MimoTrip/\(version)"]
        let session = URLSession(configuration: config, delegate: NoRedirect(), delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        let (bytes, response) = try await session.bytes(from: url)
        guard let http = response as? HTTPURLResponse, (200...299).contains(http.statusCode) else { throw InputError.invalid }
        guard response.expectedContentLength <= Int64(limit) else { throw InputError.oversized }
        var body = Data()
        for try await byte in bytes {
            guard body.count < limit else { throw InputError.oversized }
            body.append(byte)
        }
        source = text
        info = SubscriptionInfo(userInfo:http.value(forHTTPHeaderField:"Subscription-Userinfo"),
                                interval:http.value(forHTTPHeaderField:"Profile-Update-Interval"))
        text = String(decoding: body, as: UTF8.self)
    }
    let nodes = try ProfileParser.parse(text)
    guard !nodes.isEmpty else { throw InputError.invalid }
    return (nodes, source, info)
}

@MainActor
final class Client: ObservableObject {
    private(set) var revision: UInt64 = 0
    private(set) var ruleSummary = RuleFile.Summary("")
    @Published var library = Library() {
        didSet {
            revision &+= 1
            if library.rules != oldValue.rules { ruleSummary = RuleFile.Summary(library.rules) }
        }
    }
    @Published var status: NEVPNStatus = .disconnected
    @Published var busy = false
    @Published private(set) var saved = false
    @Published private(set) var saving = false
    @Published private(set) var saveFailed = false
    @Published private(set) var receipt: UUID?
    @Published private(set) var allowedToSave = false
    @Published private(set) var vpnConsent = VPNConsent.forApp()
    @Published var dirty = false
    @Published var message: String?
    @Published var latency: String?
    @Published var samples: [Sample] = []
    @Published private(set) var memory: [MemorySample] = []
    @Published var totals: (UInt64,UInt64) = (0,0)
    @Published var since: Date?
    @Published var origin = "TW"
    @Published var endpoint = "US"
    @Published var metered = false {
        didSet { if oldValue != metered { resetCounters() } }
    }
    @Published var probing = false
    private var previous: (UInt64,UInt64,Date)?
    private var pendingStats: (id: UUID, sent: Date)?
    private var inactiveObserver: NSObjectProtocol?
    private var probe: NWConnection?
    private var manager: NETunnelProviderManager?
    private var observer: NSObjectProtocol?
    private var tunnelId: String { (Bundle.main.bundleIdentifier ?? "org.example.mimotrip.proxy") + ".tunnel" }
    private let system = SystemStatus()
    private var ready = false
    private var storedNodes = 0
    var hasProfile: Bool {
        !library.nodes.isEmpty || library.url != nil || !library.rules.isEmpty
            || library.smartGroups?.isEmpty == false || library.mode != .proxy || engine != .auto
    }
    var needsSave: Bool { saved ? dirty : hasProfile }
    var canSave: Bool { allowedToSave && !busy && !saving && needsSave }
    var removingStoredNodes: Bool { storedNodes > 0 && library.nodes.isEmpty }
    var engine:Choice { library.preferred ?? .auto }
    var resolved:Choice? {
        if library.mode != .direct && library.current == nil { return nil }
        return try? EngineBridge.plan(engine,mode:library.mode.rawValue,input:library.mode == .direct ? "" : library.current?.link ?? "",rules:library.mode == .rule ? library.rules : "").0
    }
    func choose(_ next:Choice) {
        guard !locked, next != engine else { return }
        do {
            if library.current != nil || library.mode == .direct {
                _ = try EngineBridge.plan(next,mode:library.mode.rawValue,input:library.mode == .direct ? "" : library.current?.link ?? "",rules:library.mode == .rule ? library.rules : "")
            }
            library.preferred = next
            dirty = true
        } catch { message = error.localizedDescription }
    }
    var connected: Bool { status == .connected }
    var active: Bool { ![.invalid,.disconnected].contains(status) }
    // This lock guards the active connection, never browsing or sharing a snapshot.
    var locked: Bool { busy || active }
    func canEdit(_ node: ProxyNode) -> Bool {
        !busy && (!active || node.id != library.current?.id)
    }
    var headline: String {
        switch status {
        case .connected: MLS("已連線")
        case .connecting: MLS("連線中")
        case .reasserting: MLS("重新連線中")
        case .disconnecting: MLS("正在中斷")
        default: MLS("未連線")
        }
    }
    struct Sample: Identifiable {
        let id = UUID()
        let up: Double
        let down: Double
    }
    struct MemorySample {
        let app: UInt64
        let tunnel: UInt64
        let peak: UInt64
        let core: Choice?
    }
    private struct ProviderStats: Decodable {
        let up, down: UInt64
        let footprint, peak: UInt64?
        let engine: String?
    }

    func restore() async {
        #if targetEnvironment(simulator) || MIMO_PREVIEW
        if ready && ProcessInfo.processInfo.arguments.contains("--ui-connected-share") { return }
        #endif
        guard !ready else { updateStatus(); return }
        ready = true
        #if targetEnvironment(simulator) || MIMO_PREVIEW
        if ProcessInfo.processInfo.arguments.contains("--ui-qr-selection") {
            let nodes = try? ProfileParser.parse("vless://00000000-0000-4000-a000-000000000001@tokyo.example.test:443?security=tls&encryption=none#Tokyo")
            if let nodes { try? library.replace(nodes, source: nil, details: nil, append: false) }
            return
        }
        if ProcessInfo.processInfo.arguments.contains("--ui-connected-share") {
            // This preview never reads the user's vault, activates VPN, or contacts a server.
            let fixtures = ["Tokyo", "Osaka"].enumerated().map { i, name in
                ProxyNode(id: UUID(), name: name, host: "node\(i).example.test", port: 443,
                          kind: "vless", transport: "tcp", security: "tls",
                          link: "vless://00000000-0000-4000-a000-000000000001@node\(i).example.test:443?security=tls&encryption=none&type=tcp#\(name)")
            }
            try? library.replace(fixtures, source: nil, details: nil, append: false)
            library.rules = "DOMAIN,local.example.test,DIRECT\nMATCH,REJECT"
            status = ProcessInfo.processInfo.arguments.contains("--ui-connecting") ? .connecting : .connected
            return
        }
        if ProcessInfo.processInfo.arguments.contains("--ui-config-qr") {
            // Isolated, in-memory review with no vault or VPN access.
            library.rules = "DOMAIN,local.example.test,DIRECT\nMATCH,REJECT"
            return
        }
        if ProcessInfo.processInfo.arguments.contains("--ui-rule-qr") {
            // Keep the QR review fixture in memory, isolated from the vault.
            library.rules = "DOMAIN,local.example.test,DIRECT\nMATCH,REJECT"
            return
        }
        #endif
        #if DEBUG && targetEnvironment(simulator)
        if ProcessInfo.processInfo.arguments.contains("--ui-fixture") {
            let labels = ["Tokyo · Edge","Singapore · Core","Seattle · West","London · City"]
            let fixtures = labels.enumerated().map { i,name in
                ProxyNode(id:UUID(),name:name,host:"node\(i).example.test",port:443,kind:"vless",transport:"tcp",security:"tls",
                          link:"vless://00000000-0000-4000-a000-000000000001@node\(i).example.test:443?security=tls&encryption=none")
            }
            try? library.replace(fixtures,source:nil,details:nil,append:false)
            library.star(fixtures[1].id)
            library.rules = "DOMAIN-SUFFIX,ads.example.test,REJECT\nDOMAIN,local.example.test,DIRECT"
            allowedToSave = !ProcessInfo.processInfo.arguments.contains("--ui-vault-unavailable")
            return
        }
        #endif
        do {
            if let found = try Vault.load() {
                library = found
                storedNodes = found.nodes.count
                saved = true
            }
            allowedToSave = true
        } catch {
            allowedToSave = false
            message = MLS("無法讀取本機鑰匙圈。請解鎖裝置後重新開啟。")
        }
        #if !targetEnvironment(simulator) && !MIMO_PREVIEW
        inactiveObserver = NotificationCenter.default.addObserver(forName: UIApplication.willResignActiveNotification,
            object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor in self?.resetCounters() }
        }
        observer = NotificationCenter.default.addObserver(forName: .NEVPNStatusDidChange,
            object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor in self?.updateStatus() }
        }
        do {
            let all = try await NETunnelProviderManager.loadAllFromPreferences()
            manager = all.first { ($0.protocolConfiguration as? NETunnelProviderProtocol)?.providerBundleIdentifier == tunnelId }
            updateStatus()
        } catch { message = MLS("無法讀取 MimoTrip 的 VPN 設定。") }
        #endif
    }
    private func updateStatus() {
        let next = manager?.connection.status ?? .disconnected
        let connectedDate = manager?.connection.connectedDate
        if next == .disconnected || next == .invalid {
            if status == .connecting { message = MLS("通道未能啟動。請檢查節點、規則和 VPN 授權。") }
        }
        if next != .connected || status != next || since != connectedDate { resetCounters() }
        status = next
        since = connectedDate
        refreshSystemStatus()
    }
    func refreshSystemStatus(force: Bool = false) {
        guard ready else { return }
        system.refresh(connected: connected ? since : nil, stats: metered && previous != nil ? totals : nil, force: force)
    }
    func resetCounters() {
        pendingStats = nil
        totals = (0,0)
        samples.removeAll()
        memory.removeAll()
        previous = nil
    }
    func select(_ node: ProxyNode) {
        guard !locked else { return }
        probe?.cancel()
        probe = nil
        probing = false
        latency = nil
        library.selected = node.id
        library.remember(node.id)
        dirty = true
    }
    func previewImport(_ input: String) async -> ImportDraft? {
        guard !busy else { return nil }
        busy = true
        defer { busy = false }
        let prior = library
        do {
            let (nodes, url, info) = try await readSource(input)
            guard !Task.isCancelled else { return nil }
            return try ImportDraft(prior: prior, incoming: nodes, source: url, details: info)
        } catch is CancellationError { return nil }
        catch let error as EngineBridge.Failure { if !Task.isCancelled { message = error.reason } }
        catch InputError.tooMany { message = MLS("一次最多預覽 512 個節點。") }
        catch InputError.oversized { message = MLS("訂閱超過 2 MiB。") }
        catch { if !Task.isCancelled { message = MLS("無法預覽。請確認來源及節點格式，目前的清單未變更。") } }
        return nil
    }
    func commitImport(_ draft: ImportDraft, action: ImportDraft.Action) -> Bool {
        guard !busy else { return false }
        guard !active || action == .addOnly else {
            message = MLS("中斷連線後才可取代目前設定。")
            return false
        }
        do {
            library = try draft.applying(action, to: library, active: active)
            dirty = true
            probe?.cancel()
            probe = nil
            probing = false
            latency = nil
            return true
        } catch InputError.tooMany {
            message = MLS("清單已滿，請先移除不再使用的節點。")
            return false
        } catch {
            message = MLS("清單已變更。請重新預覽後再匯入。")
            return false
        }
    }
    func commitConfig(_ next: Library, reviewed: UInt64) -> Bool {
        guard !busy, !saving, revision == reviewed,
              !active || next.preservesConnection(of: library) else { return false }
        if library.current != next.current {
            probe?.cancel()
            probe = nil
            probing = false
            latency = nil
        }
        library = next
        dirty = true
        return true
    }
    func previewRefresh(_ address: String) async -> SubscriptionChange? {
        guard !busy, library.subscriptions.contains(address) else {return nil}
        busy = true
        defer {busy = false}
        do {
            let (nodes,source,details) = try await readSource(address)
            guard source == address, !Task.isCancelled else {return nil}
            return try SubscriptionChange(prior:library,nodes:nodes,url:address,info:details)
        } catch InputError.tooMany {
            message = MLS("訂閱和本機編輯的節點合計超過 512 個，已保留目前清單。")
            return nil
        } catch {
            message = MLS("無法更新訂閱，已保留目前的節點與收藏。")
            return nil
        }
    }
    func accept(_ change:SubscriptionChange) {
        guard !busy else { return }
        do {
            var next = library
            try change.apply(to: &next)
            guard !active || next.preservesConnection(of: library) else {
                message = MLS("中斷連線後才可取代目前設定。")
                return
            }
            library = next
            dirty = true
            probe?.cancel()
            probe = nil
            probing = false
            latency = nil
        } catch { message = MLS("目前清單已變更，請重新檢查訂閱。") }
    }
    func editNode(_ original: ProxyNode, source: String?, to update: ProxyNode) throws {
        guard canEdit(original) else {
            throw EngineBridge.Failure(reason: MLS("請先中斷 VPN，並等待目前的操作完成。"))
        }
        do {
            try library.edit(original, source: source, to: update)
        } catch InputError.duplicate {
            throw EngineBridge.Failure(reason: MLS("清單中已有相同連線設定的節點。請改用現有節點。"))
        } catch {
            throw EngineBridge.Failure(reason: MLS("沒有變更或原節點已更新。請重新檢查清單。"))
        }
        if library.current?.id == original.id {
            probe?.cancel()
            probe = nil
            latency = nil
            probing = false
        }
        dirty = true
    }
    func removeNode(_ node:ProxyNode) {
        guard canEdit(node), library.nodes.contains(node),
              library.url == nil || library.localEdits?.contains(node.id) == true else { return }
        let selected = library.current?.id == node.id
        library.nodes.removeAll { $0.id == node.id }
        library.localEdits?.remove(node.id)
        library.favorites?.remove(node.id)
        library.recent?.removeAll { $0 == node.id }
        if selected {
            probe?.cancel()
            probe = nil
            latency = nil
            probing = false
            library.selected = library.nodes.first?.id
        }
        dirty = true
    }
    func save() async {
        guard canSave else { return }
        saving = true
        saveFailed = false
        receipt = nil
        defer { saving = false }
        let snapshot = library
        let version = revision
        do {
            try await Task.detached(priority: .userInitiated) { try Vault.save(snapshot) }.value
            storedNodes = snapshot.nodes.count
            saved = true
            // A subscription or another editor may finish while the Keychain is writing.
            dirty = version != revision
            if !dirty {
                let token = UUID()
                receipt = token
                UIAccessibility.post(notification: .announcement, argument: MLS("已儲存到本機鑰匙圈"))
                Task { [weak self] in
                    try? await Task.sleep(for: .seconds(3))
                    if self?.receipt == token { self?.receipt = nil }
                }
            }
        } catch {
            saveFailed = true
            UIAccessibility.post(notification: .announcement, argument: MLS("儲存失敗，變更仍在記憶體中"))
        }
    }
    func forget() {
        guard allowedToSave, !saving, !locked else { return }
        do {
            try Vault.clear()
            vpnConsent.reset()
            library = Library()
            dirty = false
            saved = false
            storedNodes = 0
            saveFailed = false
            receipt = nil
            probe?.cancel()
            probe = nil
            probing = false
            latency = nil
        } catch { message = MLS("無法移除本機副本。") }
    }
    // Import and refresh can be waiting on a provider while the user needs to disconnect.
    var canDisconnect: Bool { active && status != .disconnecting }
    func disconnect() {
        guard canDisconnect else { return }
        manager?.connection.stopVPNTunnel()
    }

    func resetVPNConsent() {
        vpnConsent.reset()
        UIAccessibility.post(notification: .announcement, argument: MLS("已恢復每次連線前詢問"))
    }

    // A stale sheet or a mode change between the tap and this task never
    // authorizes a different kind of connection. iOS still owns VPN permission.
    func connectAfterDisclosure(_ intent: VPNConsent.Intent) async {
        guard !locked, library.mode == .direct || library.current != nil,
              vpnConsent.accept(intent, current: library.mode) else { return }
        #if targetEnvironment(simulator) || MIMO_PREVIEW
        message = MLS("此環境可以匯入及管理節點。VPN 通道需要裝有完整簽署版的 iPhone 或 iPad。")
        #else
        busy = true
        defer { busy = false }
        do {
            let input = library.mode == .direct ? "" : library.current?.link ?? ""
            let rules = library.mode == .rule ? library.rules : ""
            let (chosen,_) = try EngineBridge.plan(engine,mode:library.mode.rawValue,input:input,rules:rules)
            let options: [String:NSObject] = ["mode": library.mode.rawValue as NSString,
                "engine":chosen.rawValue as NSString,"input":input as NSString,"rules":rules as NSString]
            let provider = manager ?? NETunnelProviderManager()
            let config = NETunnelProviderProtocol()
            config.providerBundleIdentifier = tunnelId
            config.serverAddress = "MimoTrip"
            provider.localizedDescription = "MimoTrip"
            provider.protocolConfiguration = config
            provider.isEnabled = true
            try await provider.saveToPreferences()
            try await provider.loadFromPreferences()
            guard let session = provider.connection as? NETunnelProviderSession else { throw InputError.invalid }
            manager = provider
            try session.startTunnel(options: options)
            updateStatus()
        } catch let error as EngineBridge.Failure { message = error.reason }
        catch { message = MLS("無法啟動 VPN。請檢查裝置授權與節點格式。") }
        #endif
    }
    func sample() {
        guard metered, connected, UIApplication.shared.applicationState == .active,
              let session = manager?.connection as? NETunnelProviderSession else { return }
        let now = Date()
        if let pendingStats {
            guard now.timeIntervalSince(pendingStats.sent) >= 2.5 else { return }
            resetCounters()
        }
        let id = UUID()
        pendingStats = (id, now)
        do {
            try session.sendProviderMessage(Data("stats".utf8)) { [weak self] data in
                Task { @MainActor in
                    guard let self, self.pendingStats?.id == id else { return }
                    self.pendingStats = nil
                    guard self.connected, self.metered, UIApplication.shared.applicationState == .active,
                          Date().timeIntervalSince(now) < 2.5, let data,
                          let result = try? JSONDecoder().decode(ProviderStats.self, from: data) else {
                        self.resetCounters()
                        return
                    }
                    self.record(result)
                }
            }
        } catch { resetCounters() }
    }
    private func record(_ reading: ProviderStats) {
        let now = Date()
        let core = reading.engine.flatMap(Choice.init(rawValue:))
        if let (up, down, time) = previous {
            let elapsed = now.timeIntervalSince(time)
            if reading.up < up || reading.down < down || memory.last?.core != core || elapsed > 3 {
                resetCounters()
            } else {
                samples.append(.init(up: Double(reading.up - up) / max(0.05, elapsed),
                                     down: Double(reading.down - down) / max(0.05, elapsed)))
                if samples.count > 32 { samples.removeFirst() }
            }
        }
        totals = (reading.up, reading.down)
        system.sample(since: since, up: reading.up, down: reading.down)
        previous = (reading.up, reading.down, now)
        memory.append(.init(app: ProcessMemory.bytes(), tunnel: reading.footprint ?? 0,
                            peak: reading.peak ?? 0, core: core))
        if memory.count > 32 { memory.removeFirst() }
    }
    func test() {
        guard let node = library.current, node.supportsTCPProbe, let p = UInt16(exactly: node.port).flatMap({NWEndpoint.Port(rawValue:$0)}),
              !probing, !locked else { return }
        let connection = NWConnection(host: .init(node.host), port:p,using:.tcp)
        let start = Date()
        probing = true
        probe = connection
        func finish(_ value: String) {
            guard probe === connection else { return }
            probe = nil
            latency = value
            probing = false
            connection.stateUpdateHandler = nil
            connection.cancel()
        }
        connection.stateUpdateHandler = { state in
            Task { @MainActor in
                switch state {
                case .ready: finish(MLS("%d ms", Int(Date().timeIntervalSince(start)*1000)))
                case .failed: finish(MLS("無法連線"))
                default: break
                }
            }
        }
        connection.start(queue:.main)
        Task { try? await Task.sleep(for:.seconds(5)); finish(MLS("逾時")) }
    }
}
