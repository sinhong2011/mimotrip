import Foundation
import XrayRust

/// One xray-rust 0.12.0 core per extension. All C lifecycle calls are exclusive.
enum RustLite {
    private final class State: @unchecked Sendable {
        let lock = NSLock()
        var handle: OpaquePointer?
    }
    private static let state = State()

    private enum Failure: LocalizedError {
        case setup
        var errorDescription: String? { MLS("Rust Lite 無法啟動，請檢查節點及代理設定。") }
    }

    private static func check(_ status: XrayStatus) throws {
        guard status == XRAY_STATUS_OK else { throw Failure.setup }
    }

    static func start(_ configuration: [String: Any], fd: Int32) throws {
        state.lock.lock()
        defer { state.lock.unlock() }
        guard state.handle == nil, xray_ffi_version_major() == 1, xray_ffi_version_minor() >= 19,
              let inbounds = configuration["inbounds"] as? [[String: Any]], inbounds.count == 1,
              let inbound = inbounds.first, let kind = inbound["protocol"] as? String,
              JSONSerialization.isValidJSONObject(configuration) else { throw Failure.setup }
        if fd == -1 {
            // A benchmark may run without an NE tunnel, on loopback only.
            guard kind == "socks", inbound["listen"] as? String == "127.0.0.1",
                  let port = inbound["port"] as? Int, (1...65535).contains(port)
            else { throw Failure.setup }
        } else {
            guard fd >= 0, kind == "tun" else { throw Failure.setup }
        }
        let data = try JSONSerialization.data(withJSONObject: configuration)
        guard data.count <= 2 * 1024 * 1024 else { throw Failure.setup }

        // Error strings may contain credentials. Use only status codes.
        guard let handle = xray_core_new(nil) else { throw Failure.setup }
        do {
            try check(xray_core_set_runtime_worker_threads(handle, 2, nil))
            if fd >= 0 {
                let settings = inbound["settings"] as? [String: Any]
                let mtu = settings?["mtu"] as? Int ?? 1400
                guard (1280...9000).contains(mtu) else { throw Failure.setup }
                // NetworkExtension owns the descriptor, including on failure.
                try check(xray_core_set_tun_fd(handle, fd,
                    Int32(XRAY_TUN_FD_PACKET_FORMAT_DARWIN_UTUN.rawValue),
                    Int32(XRAY_TUN_FD_CLOSE_POLICY_BORROWED.rawValue), nil))
                try check(xray_core_set_tun_runtime_profile(handle,
                    Int32(XRAY_TUN_RUNTIME_PROFILE_LOW_MEMORY.rawValue), nil))
                try check(xray_core_set_tun_mtu(handle, UInt32(mtu), nil))
            }
            try String(decoding: data, as: UTF8.self).withCString { json in
                try check(xray_core_load_config_json(handle, json, nil))
            }
            try check(xray_core_start(handle, nil))
            state.handle = handle
        } catch {
            xray_core_free(handle)
            throw Failure.setup
        }
    }

    static func stop() {
        state.lock.lock()
        defer { state.lock.unlock() }
        guard let handle = state.handle else { return }
        state.handle = nil
        _ = xray_core_stop(handle, nil)
        xray_core_free(handle)
    }
}
