import Foundation

/// Permission to skip MimoTrip's in-app disclosure only. Bump the version
/// when the disclosure changes. Never persist a node, URL or rule here.
struct VPNConsent {
    enum Intent {
        case confirmed(Route, remember: Bool)
        case remembered(Route)
    }

    private static let key = "vpn.disclosure.v1.modes"
    private let defaults: UserDefaults?
    private(set) var modes: [Route]

    init(defaults: UserDefaults? = .standard) {
        self.defaults = defaults
        let values = defaults?.stringArray(forKey: Self.key) ?? []
        modes = Route.allCases.filter { values.contains($0.rawValue) }
    }

    static func forApp() -> Self {
        #if DEBUG && targetEnvironment(simulator)
        if ProcessInfo.processInfo.arguments.contains("--ui-fixture") { return Self(defaults: nil) }
        #endif
        return Self()
    }

    mutating func accept(_ intent: Intent, current: Route) -> Bool {
        switch intent {
        case .confirmed(let mode, let remember):
            guard mode == current else { return false }
            if remember && !modes.contains(mode) {
                modes.append(mode)
                defaults?.set(modes.map(\.rawValue), forKey: Self.key)
            }
            return true
        case .remembered(let mode):
            return mode == current && modes.contains(mode)
        }
    }

    mutating func reset() {
        modes.removeAll()
        defaults?.removeObject(forKey: Self.key)
    }
}
