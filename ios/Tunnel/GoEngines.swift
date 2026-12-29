import Foundation
import MimoGo

/// Configurations are created locally by the shared planner. The tunnel owns
/// the utun descriptor. A descriptor of -1 is reserved for the loopback test.
enum GoEngines {
    enum Failure: LocalizedError {
        case invalidConfiguration, startup

        var errorDescription: String? {
            switch self {
            case .invalidConfiguration: MLS("VPN 設定無效，請檢查節點與分流規則。")
            case .startup: MLS("核心啟動失敗，請檢查節點及核心設定。")
            }
        }
    }

    static func start(_ engine: String, _ configuration: [String: Any], fd: Int32) throws {
        let kind: Int32
        switch engine {
        case "xray": kind = 1
        case "sing-box": kind = 2
        case "mihomo": kind = 3
        default: throw Failure.invalidConfiguration
        }
        guard fd == -1 || fd >= 3 else { throw Failure.invalidConfiguration }
        let local = fd == -1
        var config = configuration
        if kind == 3 {
            guard config["allow-lan"] as? Bool == false,
                  config["bind-address"] as? String == "127.0.0.1",
                  config["dns"] is [String: Any],
                  (config["dns"] as? [String: Any])?["enable"] as? Bool == false,
                  Set(config.keys).isSubset(of: [
                    "mode", "bind-address", "allow-lan", "ipv6", "log-level", "dns",
                    "proxies", "rules", "sniffer", "mixed-port", "tun"
                  ]) else { throw Failure.invalidConfiguration }
            if local {
                guard config["tun"] == nil, validPort(config["mixed-port"]) else {
                    throw Failure.invalidConfiguration
                }
            } else {
                guard config["mixed-port"] == nil, var tun = config["tun"] as? [String: Any],
                      tun["enable"] as? Bool == true else { throw Failure.invalidConfiguration }
                tun.removeValue(forKey: "file-descriptor")
                tun["auto-route"] = false
                tun["recvmsgx"] = false
                tun["auto-redirect"] = false
                tun["auto-detect-interface"] = false
                tun["inet6-address"] = ["fd5c:1c55:74c2::1/64"]
                config["tun"] = tun
            }
            config["log-level"] = "silent"
            config["profile"] = ["store-selected": false, "store-fake-ip": false]
        } else {
            guard let inbounds = config["inbounds"] as? [[String: Any]], inbounds.count == 1,
                  let input = inbounds.first, config["env"] == nil, config["api"] == nil,
                  config["experimental"] == nil, config["metrics"] == nil,
                  config["services"] == nil else { throw Failure.invalidConfiguration }
            let type = input[kind == 1 ? "protocol" : "type"] as? String
            if local {
                guard type == (kind == 1 ? "socks" : "mixed"),
                      input["listen"] as? String == "127.0.0.1",
                      validPort(input[kind == 1 ? "port" : "listen_port"]) else {
                    throw Failure.invalidConfiguration
                }
            } else if type != "tun" {
                throw Failure.invalidConfiguration
            }
            if kind == 1 {
                config["log"] = ["loglevel": "none", "access": "none", "error": "none"]
            } else {
                config["log"] = ["disabled": true]
            }
        }
        // Mihomo reads JSON through a YAML decoder, which rejects Foundation's
        // optional escaped slashes in CIDR rules, paths, and tunnel addresses.
        var bytes = try JSONSerialization.data(withJSONObject: config, options: [.withoutEscapingSlashes])
        let count = bytes.count
        guard (2 ... 2_097_152).contains(count) else { throw Failure.invalidConfiguration }
        defer { bytes.resetBytes(in: 0 ..< count) }
        let code = bytes.withUnsafeMutableBytes { (buffer: UnsafeMutableRawBufferPointer) in
            MimoGoStart(kind, buffer.baseAddress, Int32(count), fd)
        }
        guard code == 0 else { throw Failure.startup }
    }

    private static func validPort(_ value: Any?) -> Bool {
        guard let port = value as? Int else { return false }
        return (1 ... 65535).contains(port)
    }

    static func stop() { MimoGoStop() }
}
