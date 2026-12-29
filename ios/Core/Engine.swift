import Foundation
import MimoEngine

enum Choice: String, Codable, CaseIterable, Identifiable {
    case auto, xray, sing = "sing-box", mihomo, lite = "rust-lite"
    var id: String { rawValue }
    var title: String {
        switch self {
        case .auto: return MLS("自動選擇")
        case .xray: return "Xray-core"
        case .sing: return "sing-box"
        case .mihomo: return "mihomo"
        case .lite: return "Rust Lite"
        }
    }
    var argument: Any { if self == .auto { return NSNull() }; return rawValue }
}

enum EngineBridge {
    struct Failure: LocalizedError {
        let reason: String
        init(reason: String) { self.reason = engineMessage(reason) }
        var errorDescription: String? { reason }
    }
    typealias Object = [String: Any]
    static func command(_ request: Object) throws -> Object {
        var bytes = try JSONSerialization.data(withJSONObject:request)
        defer { bytes.resetBytes(in: 0 ..< bytes.count) }
        let result = bytes.withUnsafeBytes { raw in
            mimo_command_v1(raw.bindMemory(to:UInt8.self).baseAddress,raw.count)
        }
        guard let ptr = result else { throw Failure(reason:"Mimo Engine 指令過大或無法解析。") }
        defer { mimo_release_v1(ptr) }
        let data = Data(bytesNoCopy:ptr,count:strlen(ptr),deallocator:.none)
        guard let answer = try JSONSerialization.jsonObject(with:data) as? Object else { throw Failure(reason:"核心回覆無效。") }
        if let error = answer["error"] as? String { throw Failure(reason:error) }
        return answer
    }

    static func plan(_ engine:Choice, mode:String, input:String, rules:String) throws -> (Choice,Object) {
        let reply = try command(["op":"plan","input":input,"engine":engine.argument,
                                 "mode":mode,"rules":rules,"available":15])
        guard let key = reply["engine"] as? String, let chosen = Choice(rawValue:key), chosen != .auto,
              let config = reply["config"] as? Object else { throw Failure(reason:"無法產生代理設定。") }
        return (chosen,config)
    }
}

// Mach reports physical footprint, including compressed pages. This is distinct from RSS.
// These counters are for our own process and never enumerate other apps.
enum ProcessMemory {
    static func bytes() -> UInt64 { snapshot().current }
    static func snapshot() -> (current:UInt64, peak:UInt64) {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.stride / MemoryLayout<integer_t>.stride)
        let result = withUnsafeMutablePointer(to:&info) { ptr in
            ptr.withMemoryRebound(to:integer_t.self,capacity:Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        guard result == KERN_SUCCESS else { return (0,0) }
        let current = UInt64(info.phys_footprint)
        return (current, max(current, UInt64(clamping: info.ledger_phys_footprint_peak)))
    }
}
