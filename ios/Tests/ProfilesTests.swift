// From project root on Apple silicon, with the host mimo-engine archive built:
// swiftc -swift-version 5 -I engine/include ios/Core/{Engine,Profiles}.swift ios/Tests/ProfilesTests.swift target/aarch64-apple-darwin/release/libmimo_engine.a -o profiles-v3
import Foundation

@main
struct ProfilesTests {
    typealias Object = EngineBridge.Object

    static func checkPlans(_ uri: String) throws {
        let node = try ProfileParser.parse(uri)[0]
        let title = "東京 · Test / #42"
        let share = try EngineBridge.command(["op": "node_share", "input": node.link, "name": title])
        guard let link = share["link"] as? String, link.hasPrefix("vless://") else { fatalError() }
        let parsed = try ProfileParser.parse(link)
        precondition(parsed.count == 1 && parsed[0].link == node.link && parsed[0].name == title)
        let rules = "DOMAIN,ad.example.test,REJECT\nDOMAIN-SUFFIX,example.test,DIRECT"
        for choice in [Choice.xray, .sing, .mihomo, .lite] {
            let (selected, plan) = try EngineBridge.plan(choice, mode: "rule", input: node.link, rules: rules)
            precondition(selected == choice)
            // Older Keychain records store the original link. Both paths must
            // produce the same validated configuration, including rule order.
            let (oldChoice, legacy) = try EngineBridge.plan(choice, mode: "rule", input: uri, rules: rules)
            precondition(oldChoice == choice && NSDictionary(dictionary: plan).isEqual(to: legacy))
            let inputs = plan["inbounds"] as? [Object]
            let outputs = plan["outbounds"] as? [Object]
            switch choice {
            case .xray, .lite:
                precondition(inputs?.count == 1 && inputs?.first?["protocol"] as? String == "tun")
                precondition(outputs?.first?["protocol"] as? String == "vless")
                let routes = (plan["routing"] as? Object)?["rules"] as? [Object]
                precondition(routes?.first?["outboundTag"] as? String == "reject")
            case .sing:
                precondition(inputs?.count == 1 && inputs?.first?["type"] as? String == "tun")
                precondition(outputs?.first?["type"] as? String == "vless")
                let routes = (plan["route"] as? Object)?["rules"] as? [Object]
                let actions = routes?.prefix(2).compactMap { $0["action"] as? String }
                precondition(actions == ["sniff", "reject"])
            case .mihomo:
                precondition((plan["tun"] as? Object)?["enable"] as? Bool == true && plan["mixed-port"] == nil)
                precondition((plan["proxies"] as? [Object])?.first?["type"] as? String == "vless")
                precondition((plan["rules"] as? [String])?.first == "DOMAIN,ad.example.test,REJECT")
            case .auto:
                preconditionFailure("Expected an explicit engine")
            }
            let (_, direct) = try EngineBridge.plan(choice, mode: "direct", input: node.link, rules: "")
            let bytes = try JSONSerialization.data(withJSONObject: direct)
            precondition(!String(decoding: bytes, as: UTF8.self).contains(node.host))
        }
    }

    static func main() throws {
        try checkManualNodes()
        try checkPlans("vless://00000000-0000-4000-a000-000000000001@node.example.test:443?security=tls&encryption=none&sni=front.example.test")
        let key = Data(repeating: 7, count: 32).base64EncodedString().replacingOccurrences(of: "=", with: "")
        let link = "vless://sample@example.org:443?type=tcp&security=reality&encryption=none&pbk=\(key)&sid=00bf&spx=%2Fdemo&fp=chrome&sni=front.example.org&flow=xtls-rprx-vision#%E5%8F%B0%E5%8C%97"
        let before = try ProfileParser.replacement(link)
        let front = try ProfileParser.serverName(before)
        precondition(front == "front.example.org")
        let changed = try ProfileParser.edit(before, name:"Local", host:"new.example.org", port:"8443",
                                             serverName:"new-front.example.org")
        let changedSNI = try ProfileParser.serverName(changed)
        precondition(changedSNI == "new-front.example.org")
        precondition(changed.host == "new.example.org" && changed.port == 8443 && changed.name == "Local")
        let restored = try ProfileParser.edit(changed,name:before.name,host:before.host,port:"443",serverName:front)
        precondition(restored.link == before.link)
        let rotated = try ProfileParser.edit(before,name:before.name,host:before.host,port:"443",
                                             serverName:nil,credential:"replacement")
        let data = try JSONSerialization.jsonObject(with: Data(rotated.link.utf8)) as! Object
        precondition((data["settings"] as? Object)?["id"] as? String == "replacement")
        precondition((try? ProfileParser.replacement(link + "\n" + link)) == nil)
        precondition((try? ProfileParser.edit(before,name:"X",host:"invalid:host",port:"443",serverName:nil)) == nil)
        precondition((try? ProfileParser.edit(before,name:"X",host:"a.test",port:"65536",serverName:nil)) == nil)
        for sample in [link, link.replacingOccurrences(of: "://", with: "\\://"),
                       link.replacingOccurrences(of: "://", with: ":\\/\\/"),
                       link.addingPercentEncoding(withAllowedCharacters: .alphanumerics)!] {
            let node = try ProfileParser.parse(sample)[0]
            precondition(node.name == "台北" && node.kind == "vless" && node.host == "example.org")
            precondition(node.transport == "tcp" && node.security == "reality" && node.port == 443)
            precondition(!node.maskedSummary.contains("example") && !String(reflecting: node).contains("sample"))
            let copy = try JSONDecoder().decode(ProxyNode.self, from: JSONEncoder().encode(node))
            precondition(copy == node)
            let obj = try JSONSerialization.jsonObject(with: Data(node.link.utf8)) as! Object
            let settings = obj["settings"] as! [String: Any]
            let stream = obj["streamSettings"] as! [String: Any]
            let reality = stream["realitySettings"] as! [String: String]
            precondition(obj["tag"] as? String == "proxy" && obj["protocol"] as? String == "vless")
            precondition(settings["address"] as? String == node.host && settings["flow"] as? String == "xtls-rprx-vision")
            precondition(reality["shortId"] == "00bf" && reality["spiderX"] == "/demo" && reality["password"] == key)
            let (_, config) = try EngineBridge.plan(.xray, mode: "proxy", input: copy.link, rules: "")
            let proxy = (config["outbounds"] as! [Object])[0]
            precondition(NSDictionary(dictionary: obj).isEqual(to: proxy))
            let compatible = try ProfileParser.portableReality(copy)
            precondition(compatible.id != copy.id && compatible.host == copy.host)
            for engine in [Choice.sing, .mihomo] {
                precondition((try? EngineBridge.plan(engine, mode:"proxy", input:copy.link, rules:"")) == nil)
                let (selected, _) = try EngineBridge.plan(engine, mode:"proxy", input:compatible.link, rules:"")
                precondition(selected == engine)
            }
            precondition((try? ProfileParser.portableReality(compatible)) == nil)
            let translated = try JSONSerialization.jsonObject(with: Data(compatible.link.utf8)) as! Object
            var expected = obj
            var expectedStream = stream
            var expectedSettings = reality
            expectedSettings["spiderX"] = "/"
            expectedStream["realitySettings"] = expectedSettings
            expected["streamSettings"] = expectedStream
            precondition(NSDictionary(dictionary:expected).isEqual(to:translated))
        }
        // Preserve explicit peer capabilities across the same normalized
        // import, Keychain and compatibility-copy path used by the app.
        let feature = "support-x25519mlkem768"
        let flagged = link.replacingOccurrences(of: "&fp=", with: "&\(feature)=true&fp=")
        let imported = try ProfileParser.parse(flagged)[0]
        let portable = try ProfileParser.portableReality(imported)
        let (_, meta) = try EngineBridge.plan(.mihomo, mode: "proxy", input: portable.link, rules: "")
        let relay = (meta["proxies"] as! [Object])[0]
        precondition((relay["reality-opts"] as? Object)?[feature] as? Bool == true)
        let (_, original) = try EngineBridge.plan(.xray, mode: "proxy", input: imported.link, rules: "")
        let originalOut = (original["outbounds"] as! [Object])[0]
        let originalStream = originalOut["streamSettings"] as! Object
        let originalOptions = originalStream["realitySettings"] as! Object
        precondition(originalOptions[feature] == nil && originalOptions["spiderX"] as? String == "/demo")
        let vm = Data(#"{"add":"example.org","port":443,"id":"example","net":"ws","path":"/ws","tls":"tls","aid":"0"}"#.utf8)
        let ss = Data("aes-256-gcm:example".utf8).base64EncodedString()
        let input = """
        \(link)
        unsupported://skip
        trojan://pass%40word@[2001:db8::1]:443?type=grpc&serviceName=test&allowInsecure=1
        vmess://\(vm.base64EncodedString())
        ss://\(ss)@example.org:1234#SS
        """
        let encoded = Data(input.utf8).base64EncodedString(options: [.lineLength64Characters])
        let nodes = try ProfileParser.parse(encoded)
        precondition(nodes.map(\.kind) == ["vless", "trojan", "vmess", "shadowsocks"])
        precondition(nodes[1].host == "2001:db8::1" && nodes[1].transport == "grpc")
        for node in nodes {
            let (choice, config) = try EngineBridge.plan(.xray, mode: "proxy", input: node.link, rules: "")
            let bytes = try JSONSerialization.data(withJSONObject: config)
            precondition(choice == .xray && !node.link.contains("allowInsecure"))
            precondition(!String(decoding: bytes, as: UTF8.self).contains("allowInsecure"))
        }
        for invalid in ["", "vless://private@example.org:0", "vless://private@example.org:443?security=reality",
                        "trojan://private@example.org:443?type=ws&type=tcp",
                        "ss://\(ss)@example.org:1234?plugin=private",
                        String(repeating: "x", count: 2 * 1024 * 1024 + 1),
                        String(repeating: link + "\n", count: 513)] {
            do {
                _ = try ProfileParser.parse(invalid)
                preconditionFailure("Unexpectedly accepted invalid input")
            } catch {
                precondition(!error.localizedDescription.contains("private"))
            }
        }
        print("ProfilesTests passed (Rust FFI, canonical JSON, legacy URI, 4 VLESS tunnel plans)")
    }

    static func checkManualNodes() throws {
        var form = ManualNodeForm()
        form.name = "Manual"
        form.host = "node.example.test"
        for kind in ManualNodeForm.Kind.allCases {
            form.kind = kind
            precondition(form.credential.isEmpty)
            form.credential = kind.usesID ? "sample" : "example@x:%"
            let node = try ProfileParser.create(form)
            precondition(node.name == form.name && node.port == 443 && node.host == form.host)
            precondition(node.kind == (kind == .hysteria2 ? "hysteria" : kind.rawValue))
            let parsed = try ProfileParser.parse(node.link)
            precondition(parsed.count == 1 && parsed[0].link == node.link)
        }
        form.kind = .vless
        form.credential = "sample"
        form.transport = "ws"
        form.options = ["httpHost":"ws.example.test", "path":"/test", "sni":"front.example.test", "alpn":"h2"]
        let ws = try ProfileParser.create(form)
        precondition(ws.transport == "ws")
        form.security = "reality"
        precondition(form.transport == "tcp" && form.fields["httpHost"] == nil && form.fields["alpn"] == nil)
        precondition((try? ProfileParser.create(form)) == nil)
        form.vision = true
        form.options["pbk"] = String(repeating:"A", count:43)
        let reality = try ProfileParser.create(form)
        precondition(reality.security == "reality" && reality.link.contains("xtls-rprx-vision"))
        form.transport = "grpc"
        precondition(!form.vision && form.fields["flow"] == nil)
        form.security = "none"
        precondition(form.fields["sni"] == nil && form.fields["pbk"] == nil)
        form.name = ""
        let fallback = try ProfileParser.create(form)
        precondition(fallback.name == form.host)
        form.port = "65536"
        precondition((try? ProfileParser.create(form)) == nil)
    }
}
