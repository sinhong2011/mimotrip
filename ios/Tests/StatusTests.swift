import Foundation

@main
struct StatusTests {
    static func main() throws {
        let t = Date(timeIntervalSinceReferenceDate: 98000)
        let snapshot = ConnectionStatus(since: t, core: .lite, mode: .proxy, checked: t)
        precondition(snapshot.isCurrent(at: t.addingTimeInterval(899)))
        precondition(!snapshot.isCurrent(at: t.addingTimeInterval(900)))
        precondition(!snapshot.isCurrent(at: t.addingTimeInterval(-10)))
        let data = try JSONEncoder().encode(snapshot)
        let fields = try JSONSerialization.jsonObject(with: data) as! [String: Any]
        precondition(Set(fields.keys) == ["since","core","mode","checked"])
        let copy = try JSONDecoder().decode(ConnectionStatus.self, from: data)
        precondition(copy == snapshot)
        let off = ConnectionStatus.off(at: t)
        precondition(off.since == nil && off.mode == nil && off.core == nil)
        precondition(copy.traffic == nil && off.recentTraffic(at: t) == nil)
        let zero = ConnectionStatus.Traffic(up: 0, down: 0, at: t)
        precondition(zero.downloadFraction == nil && zero.upRate == nil && zero.downRate == nil)
        let now = t.addingTimeInterval(2)
        let totals = ConnectionStatus.Traffic(up: 120, down: 360, at: now, previous: zero)
        precondition(totals.upRate == 60 && totals.downRate == 180 && totals.downloadFraction == 0.75)
        let summary = ConnectionStatus(since: t, core: .lite, mode: .rule, checked: now, traffic: totals)
        let encoded = try JSONEncoder().encode(summary)
        let dictionary = try JSONSerialization.jsonObject(with: encoded) as! [String:Any]
        let traffic = dictionary["traffic"] as! [String:Any]
        precondition(encoded.count < 1024 && Set(dictionary.keys) == ["since","core","mode","checked","traffic"])
        precondition(Set(traffic.keys) == ["up","down","sampled","upRate","downRate"])
        let recovered = try JSONDecoder().decode(ConnectionStatus.self, from: encoded)
        precondition(recovered == summary && recovered.recentTraffic(at: now) == totals)
        precondition(recovered.recentTraffic(at: summary.expiry) == nil)
        let restarted = ConnectionStatus(since: now, core: .sing, mode: .direct, checked: now, traffic: zero)
        precondition(restarted.recentTraffic(at: now) == nil)
        let reset = ConnectionStatus.Traffic(up: 10, down: 500, at: now.addingTimeInterval(1), previous: totals)
        precondition(reset.upRate == nil && reset.downRate == nil)
        let pause = ConnectionStatus.Traffic(up: 130, down: 500, at: now.addingTimeInterval(9), previous: totals)
        precondition(pause.upRate == nil && pause.downRate == nil)
        let rollback = ConnectionStatus.Traffic(up: 130, down: 500, at: t, previous: totals)
        precondition(rollback.upRate == nil && rollback.downRate == nil)
        let full = ConnectionStatus.Traffic(up: .max, down: .max, at: t)
        precondition(full.downloadFraction == 0.5)
        print("StatusTests passed (freshness, sample intervals, resets, private schema)")
    }
}
