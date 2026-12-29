import Foundation
import Security

// Intentionally separate from the app's private library. The widget and
// provider only share this one short, closed set of display fields.
struct ConnectionStatus: Codable, Equatable {
    enum Core: String, Codable, CaseIterable {
        case xray, sing = "sing-box", mihomo, lite = "rust-lite"
        var title: String {
            switch self {
            case .xray: "Xray-core"
            case .sing: "sing-box"
            case .mihomo: "mihomo"
            case .lite: "Rust Lite"
            }
        }
    }
    enum Mode: String, Codable {
        case proxy, rule, direct
        var title: String {
            switch self {
            case .proxy: MLS("全域")
            case .rule: MLS("規則")
            case .direct: MLS("直連")
            }
        }
    }
    // Aggregate counters only. No profile names, locations, endpoints, logs or
    // credentials ever cross into the WidgetKit and Live Activity targets.
    struct Traffic: Codable, Hashable {
        let up: UInt64
        let down: UInt64
        let sampled: Date
        let upRate: Double?
        let downRate: Double?

        init(up: UInt64, down: UInt64, at date: Date, previous: Self? = nil) {
            self.up = up
            self.down = down
            sampled = date
            if let previous, up >= previous.up, down >= previous.down,
               (0.05...3).contains(date.timeIntervalSince(previous.sampled)) {
                let interval = date.timeIntervalSince(previous.sampled)
                upRate = Double(up - previous.up) / interval
                downRate = Double(down - previous.down) / interval
            } else {
                // A first point, pause, reset or clock adjustment is not zero speed.
                upRate = nil
                downRate = nil
            }
        }
        var downloadFraction: Double? {
            let total = Double(up) + Double(down)
            return total > 0 ? Double(down) / total : nil
        }
    }
    let since: Date?
    let core: Core?
    let mode: Mode?
    let checked: Date
    var traffic: Traffic?

    static let kind = "MimoConnection"
    static let lifetime: TimeInterval = 15 * 60
    var expiry: Date { checked.addingTimeInterval(Self.lifetime) }
    static func off(at date: Date = Date()) -> Self {
        Self(since: nil, core: nil, mode: nil, checked: date)
    }
    func isCurrent(at now: Date) -> Bool {
        checked <= now.addingTimeInterval(5) && now < expiry &&
            (since.map { $0 <= now.addingTimeInterval(5) } ?? true)
    }

    func recentTraffic(at now: Date) -> Traffic? {
        guard isCurrent(at: now), let since, let traffic, traffic.sampled >= since,
              traffic.sampled <= now.addingTimeInterval(5),
              now.timeIntervalSince(traffic.sampled) < Self.lifetime else { return nil }
        return traffic
    }

    private static var query: [String: Any]? {
        guard let group = Bundle.main.object(forInfoDictionaryKey: "MimoStatusGroup") as? String,
              !group.isEmpty, !group.contains("$") else { return nil }
        return [kSecClass as String: kSecClassGenericPassword,
                kSecAttrAccessGroup as String: group,
                kSecAttrService as String: "MimoTrip.Widget.Status",
                kSecAttrAccount as String: "connection-v1"]
    }

    static func latest() -> Self? {
        guard var match = query else { return nil }
        match[kSecReturnData as String] = true
        var result: CFTypeRef?
        guard SecItemCopyMatching(match as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data, data.count < 1024 else { return nil }
        return try? JSONDecoder().decode(Self.self, from: data)
    }

    @discardableResult
    func publish() -> Bool {
        guard let match = Self.query, let data = try? JSONEncoder().encode(self) else { return false }
        let change: [String: Any] = [
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        ]
        let result = SecItemUpdate(match as CFDictionary, change as CFDictionary)
        if result == errSecItemNotFound {
            return SecItemAdd(match.merging(change) { _, new in new } as CFDictionary, nil) == errSecSuccess
        }
        return result == errSecSuccess
    }
}
