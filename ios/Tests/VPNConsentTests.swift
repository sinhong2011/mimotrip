import Foundation

@main
struct VPNConsentTests {
    static func main() {
        let suite = "MimoTrip.tests.disclosure.\(UUID().uuidString)"
        let prefs = UserDefaults(suiteName: suite)!
        defer { prefs.removePersistentDomain(forName: suite) }

        var consent = VPNConsent(defaults: prefs)
        precondition(consent.modes.isEmpty)
        precondition(!consent.accept(.remembered(.proxy), current: .proxy))
        precondition(consent.accept(.confirmed(.proxy, remember: false), current: .proxy))
        precondition(VPNConsent(defaults: prefs).modes.isEmpty)
        precondition(!consent.accept(.confirmed(.proxy, remember: true), current: .direct))
        precondition(VPNConsent(defaults: prefs).modes.isEmpty)

        precondition(consent.accept(.confirmed(.proxy, remember: true), current: .proxy))
        var restored = VPNConsent(defaults: prefs)
        precondition(restored.accept(.remembered(.proxy), current: .proxy))
        precondition(!restored.accept(.remembered(.proxy), current: .direct))
        precondition(!restored.accept(.remembered(.direct), current: .direct))
        precondition(!restored.accept(.remembered(.rule), current: .rule))
        precondition(restored.accept(.confirmed(.rule, remember: true), current: .rule))
        precondition(restored.accept(.confirmed(.rule, remember: true), current: .rule))
        precondition(restored.modes.count == 2)
        restored.reset()
        precondition(!restored.accept(.remembered(.rule), current: .rule))
        precondition(VPNConsent(defaults: prefs).modes.isEmpty)
        print("VPNConsentTests passed")
    }
}
