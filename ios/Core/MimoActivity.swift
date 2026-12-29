import ActivityKit
import Foundation

struct MimoActivity: ActivityAttributes {
    struct ContentState: Codable, Hashable {
        let checked: Date
        var traffic: ConnectionStatus.Traffic?
    }
    let since: Date
    let core: ConnectionStatus.Core?
    let mode: ConnectionStatus.Mode?
}
