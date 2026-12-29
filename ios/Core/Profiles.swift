import Foundation

// Preserve the Keychain schema of build 2. "link" may be an old URI or the new
// normalized single outbound. The Rust engine validates both before connecting.
struct ProxyNode: Codable, Identifiable, Equatable, CustomStringConvertible, CustomDebugStringConvertible {
    let id: UUID
    let name: String
    let host: String
    let port: Int
    let kind: String
    let transport: String
    let security: String
    let link: String

    var supportsTCPProbe: Bool {
        !["hysteria", "hysteria2", "hy2", "tuic"].contains(kind.lowercased()) &&
        !["hysteria", "quic", "kcp", "mkcp"].contains(transport.lowercased())
    }
    var maskedSummary: String { "\(kind.uppercased()) · \(transport.uppercased()) · \(security.uppercased()) · ••••:\(port)" }
    var description: String { maskedSummary }
    var debugDescription: String { maskedSummary }
}

enum ProfileParser {
    static func parse(_ text: String) throws -> [ProxyNode] {
        try decode(["op":"import","input":text])
    }

    private static func decode(_ request: EngineBridge.Object) throws -> [ProxyNode] {
        let response = try EngineBridge.command(request)
        guard let nodes = response["nodes"] as? [EngineBridge.Object], !nodes.isEmpty else {
            throw EngineBridge.Failure(reason:MLS("找不到可用的節點。"))
        }
        return try nodes.map { node in
            var data = node
            data["id"] = UUID().uuidString
            let encoded = try JSONSerialization.data(withJSONObject:data)
            return try JSONDecoder().decode(ProxyNode.self,from:encoded)
        }
    }

    static func serverName(_ node: ProxyNode) throws -> String? {
        let result = try EngineBridge.command(["op":"node_info","input":node.link])
        return result["sni"] as? String
    }

    static func edit(_ node: ProxyNode, name: String, host: String, port: String,
                     serverName: String?, credential: String = "") throws -> ProxyNode {
        guard let value = UInt16(port.trimmingCharacters(in: .whitespacesAndNewlines)), value > 0 else {
            throw EngineBridge.Failure(reason: MLS("連接埠請填入 1 到 65535 的整數。"))
        }
        var request: EngineBridge.Object = ["op":"edit_node", "input":node.link,
                                            "name":name,"host":host,"port":Int(value)]
        if let serverName { request["sni"] = serverName }
        if !credential.isEmpty { request["credential"] = credential }
        return try single(request)
    }

    static func replacement(_ link: String) throws -> ProxyNode {
        try single(["op":"replace_node", "input":link])
    }

    static func create(_ form: ManualNodeForm) throws -> ProxyNode {
        try single(["op":"create_node", "fields":form.fields])
    }

    private static func single(_ request: EngineBridge.Object) throws -> ProxyNode {
        let nodes = try decode(request)
        guard nodes.count == 1, let only = nodes.first else {
            throw EngineBridge.Failure(reason:MLS("一次只能編輯一個節點。"))
        }
        return only
    }
}

/// The form holds only a temporary draft. The engine validates and builds the
/// normalized outbound without ever serializing the password into a share URL.
struct ManualNodeForm {
    enum Kind: String, CaseIterable {
        case vless, vmess, trojan, shadowsocks, hysteria2
        var label: String {
            switch self {
            case .vless: "VLESS"
            case .vmess: "VMess"
            case .trojan: "Trojan"
            case .shadowsocks: "Shadowsocks"
            case .hysteria2: "Hysteria 2"
            }
        }
        var usesID: Bool { self == .vless || self == .vmess }
    }

    var kind: Kind = .vless {
        didSet {
            guard oldValue != kind else { return }
            credential = ""
            options = [:]
            transport = "tcp"
            security = kind == .shadowsocks ? "none" : "tls"
            vision = false
        }
    }
    var name = ""
    var host = ""
    var port = "443"
    var credential = ""
    var security = "tls" {
        didSet {
            if !transports.contains(transport) { transport = "tcp" }
            if !canUseVision { vision = false }
        }
    }
    var transport = "tcp" {
        didSet { if !canUseVision { vision = false } }
    }
    var method = "aes-256-gcm"
    var options: [String:String] = [:]
    var vision = false

    var transports: [String] {
        if kind == .shadowsocks || kind == .hysteria2 { return [] }
        if security == "reality" { return ["tcp", "grpc", "xhttp"] }
        return ["tcp", "ws", "grpc", "httpupgrade", "xhttp"]
    }
    var canUseVision: Bool { kind == .vless && transport == "tcp" && security != "none" }

    // Switching transport or security must not activate hidden fields.
    var fields: [String:String] {
        var values = ["protocol":kind.rawValue, "host":host, "port":port,
                      "name":name, "security":security, "credential":credential]
        var keys: [String] = []
        if kind == .shadowsocks { values["method"] = method }
        if !transports.isEmpty {
            values["transport"] = transport
            if transport == "grpc" { keys += ["serviceName", "authority"] }
            if ["ws", "httpupgrade", "xhttp"].contains(transport) { keys += ["httpHost", "path"] }
        }
        if canUseVision && vision { values["flow"] = "xtls-rprx-vision" }
        if security != "none" { keys.append("sni") }
        if security == "tls" { keys.append("alpn") }
        if security != "none" && kind != .hysteria2 { keys.append("fp") }
        if security == "reality" { keys += ["pbk", "sid", "spx"] }
        for key in keys {
            if let value = options[key], !value.isEmpty { values[key] = value }
        }
        return values
    }
}

extension ProfileParser {
    // Explicit conversion only. Auto-selection and strict planning never call
    // this helper. Keep every field except Xray's custom spider path identical
    // and reject any lossy round trip through the normal Rust allowlist.
    static func portableReality(_ original: ProxyNode) throws -> ProxyNode {
        let invalid = EngineBridge.Failure(reason: MLS("這個節點無法建立相容副本。"))
        let records = try parse(original.link)
        guard records.count == 1, let node = records.first,
              node.kind == "vless", node.security == "reality",
              var output = try JSONSerialization.jsonObject(with: Data(node.link.utf8)) as? EngineBridge.Object,
              var stream = output["streamSettings"] as? EngineBridge.Object,
              var settings = stream["realitySettings"] as? EngineBridge.Object,
              let path = settings["spiderX"] as? String, path != "/", !path.isEmpty else { throw invalid }
        settings["spiderX"] = "/"
        stream["realitySettings"] = settings
        output["streamSettings"] = stream
        let data = try JSONSerialization.data(withJSONObject: output, options: .withoutEscapingSlashes)
        guard let converted = try parse(String(decoding: data, as: UTF8.self)).first,
              let checked = try JSONSerialization.jsonObject(with: Data(converted.link.utf8)) as? EngineBridge.Object,
              NSDictionary(dictionary: output).isEqual(to: checked) else { throw invalid }
        return ProxyNode(id: UUID(), name: original.name + " · " + MLS("相容"), host: converted.host, port: converted.port,
                         kind: converted.kind, transport: converted.transport, security: converted.security, link: converted.link)
    }
}
