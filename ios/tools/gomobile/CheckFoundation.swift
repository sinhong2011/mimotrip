// Run on the Mac with GoEngines.swift, the MimoGo headers and a host archive.
// Uses the same synthetic profile as engine/src/bench.rs. No VPN or remote I/O.
import Darwin
import Foundation
import MimoGo

@main
struct CheckFoundation {
    private static func unusedPort() throws -> Int {
        let fd = socket(AF_INET, SOCK_STREAM, 0)
        guard fd >= 0 else { throw TestFailure.socket }
        defer { close(fd) }
        var addr = sockaddr_in()
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_addr.s_addr = inet_addr("127.0.0.1")
        var len = socklen_t(addr.sin_len)
        let ok = withUnsafeMutablePointer(to: &addr) { p in
            p.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(fd, $0, len) == 0 && getsockname(fd, $0, &len) == 0
            }
        }
        guard ok else { throw TestFailure.socket }
        return Int(UInt16(bigEndian: addr.sin_port))
    }

    enum TestFailure: Error { case socket, encoding }

    static func main() throws {
        let config: [String: Any] = [
            "mode": "rule", "bind-address": "127.0.0.1", "allow-lan": false,
            "ipv6": true, "log-level": "silent", "dns": ["enable": false],
            "proxies": [String](), "mixed-port": try unusedPort(),
            "rules": ["IP-CIDR,127.0.0.1/32,DIRECT,no-resolve", "MATCH,REJECT"]
        ]
        let original = try JSONSerialization.data(withJSONObject: config)
        let decoded = try JSONSerialization.jsonObject(with: original) as! [String: Any]
        var escaped = original
        let count = Int32(escaped.count)
        if String(decoding: escaped, as: UTF8.self).contains(#"\/32"#) {
            let code = escaped.withUnsafeMutableBytes { (buf: UnsafeMutableRawBufferPointer) in
                MimoGoStart(3, buf.baseAddress, count, -1)
            }
            if code == 0 { MimoGoStop() }
            print("Mihomo Foundation default CIDR serialization status", code)
        }
        let normal = try JSONSerialization.data(withJSONObject: decoded, options: [.withoutEscapingSlashes])
        guard String(decoding: normal, as: UTF8.self).contains("127.0.0.1/32") else {
            throw TestFailure.encoding
        }
        try GoEngines.start("mihomo", decoded, fd: -1)
        defer { GoEngines.stop() }
        print("PASS Mihomo normalized Foundation JSON via GoEngines.start")
    }
}
