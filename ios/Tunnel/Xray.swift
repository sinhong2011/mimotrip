import Foundation

enum TunnelError: LocalizedError {
    case options, network, device, engine, cancelled
    var errorDescription: String? {
        switch self {
        case .options: return MLS("請從 MimoTrip 選取節點並連線。")
        case .network: return MLS("無法套用 VPN 網路設定。")
        case .device: return MLS("無法取得本次 VPN 的通道。")
        case .engine: return MLS("核心啟動失敗，請檢查節點及核心設定。")
        case .cancelled: return MLS("VPN 連線已取消。")
        }
    }
}

// Never accept raw inbounds, arbitrary files or management ports from IPC.
// Recreate the plan using the same Rust code running in the app.
struct TunnelPlan {
    static let mtu = 1400
    let engine: Choice
    let route: String
    let config: EngineBridge.Object

    init(options: [String:NSObject]?) throws {
        guard let options, let key = options["engine"] as? String, let choice = Choice(rawValue:key),
              choice != .auto, let mode = options["mode"] as? String else { throw TunnelError.options }
        route = mode
        (engine,config) = try EngineBridge.plan(choice,mode:mode,input:options["input"] as? String ?? "",
                                               rules:options["rules"] as? String ?? "")
    }

    func start(fd:Int32) throws {
        if engine == .lite { try RustLite.start(config,fd:fd) }
        else { try GoEngines.start(engine.rawValue,config,fd:fd) }
    }
    static func stop(_ engine:Choice) {
        if engine == .lite { RustLite.stop() } else { GoEngines.stop() }
    }
}
