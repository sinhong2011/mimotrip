import Darwin
import Foundation
import NetworkExtension

final class PacketTunnelProvider: NEPacketTunnelProvider {
    private let queue = DispatchQueue(label: "MimoTrip.Tunnel")
    private var generation = 0
    private var pending: ((Error?) -> Void)?
    private var meter: Meter?
    private var running: Choice?
    private static let address = "198.18.0.1"

    #if MIMO_WAN_LAB
    private var wanWatchdog: Task<Void, Never>?

    // A fixed lease, independent of the app's lifetime or polling cadence.
    // ContinuousClock includes sleep. A late callback cannot stop a later run.
    private func armWatchdog(_ id: Int) {
        wanWatchdog?.cancel()
        let clock = ContinuousClock()
        let deadline = clock.now.advanced(by: .seconds(35 * 60))
        wanWatchdog = Task { [weak self] in
            var wire = WANWire()
            while clock.now < deadline, wire.update(), wire.bytes < 875 * 1024 * 1024 {
                do { try await clock.sleep(for: .milliseconds(250)) } catch { return }
            }
            guard let self else { return }
            self.queue.async {
                guard self.generation == id, self.running != nil || self.pending != nil else { return }
                self.generation += 1
                self.wanWatchdog = nil
                let error = NSError(domain: "MimoTrip.WANLab", code: 35,
                                    userInfo: [NSLocalizedDescriptionKey: MLS("測試時間或流量已達上限，或無法核對用量。")])
                if let finish = self.pending {
                    self.pending = nil
                    finish(error)
                } else {
                    self.cancelTunnelWithError(error)
                }
                if let choice = self.running { TunnelPlan.stop(choice) }
                self.running = nil
                self.meter = nil
            }
        }
    }
    #endif

    override func startTunnel(options: [String: NSObject]?,
                              completionHandler: @escaping (Error?) -> Void) {
        queue.async {
            guard self.pending == nil, self.meter == nil else {
                completionHandler(TunnelError.options)
                return
            }
            let config: TunnelPlan
            do { config = try TunnelPlan(options: options) }
            catch { completionHandler(error); return }

            self.generation += 1
            let id = self.generation
            self.pending = completionHandler
            #if MIMO_WAN_LAB
            self.armWatchdog(id)
            #endif
            self.setTunnelNetworkSettings(Self.settings()) { error in
                self.queue.async {
                    // stopTunnel may have cancelled this request during network setup.
                    guard self.generation == id, let complete = self.pending else { return }
                    guard error == nil else { self.pending = nil; complete(TunnelError.network); return }
                    self.bind(config, id:id, remaining:6)
                }
            }
        }
    }

    // Network settings can complete before the address appears in getifaddrs.
    // Only restart discovery for the same pending launch, never after stopTunnel.
    private func bind(_ config:TunnelPlan, id:Int, remaining:Int) {
        guard generation == id, let complete = pending else { return }
        guard let (fd, name) = Self.utun() else {
            if remaining > 0 {
                queue.asyncAfter(deadline:.now() + .milliseconds(75)) {
                    self.bind(config,id:id,remaining:remaining-1)
                }
            } else {
                pending = nil
                complete(TunnelError.device)
            }
            return
        }
        pending = nil
        do {
            let meter = Meter(name:name)
            try config.start(fd:fd)
            self.running = config.engine
            self.meter = meter
            #if !MIMO_WAN_LAB && !MIMO_TUN_LAB
            let now = Date()
            ConnectionStatus(since: now, core: .init(rawValue: config.engine.rawValue),
                             mode: .init(rawValue: config.route), checked: now).publish()
            #endif
            complete(nil)
        } catch {
            TunnelPlan.stop(config.engine)
            complete(TunnelError.engine)
        }
    }

    override func stopTunnel(with reason: NEProviderStopReason, completionHandler: @escaping () -> Void) {
        queue.async {
            #if MIMO_WAN_LAB
            self.wanWatchdog?.cancel()
            self.wanWatchdog = nil
            #endif
            self.generation += 1
            self.pending?(TunnelError.cancelled)
            self.pending = nil
            if let choice = self.running { TunnelPlan.stop(choice) }
            self.running = nil
            self.meter = nil
            #if !MIMO_WAN_LAB && !MIMO_TUN_LAB
            ConnectionStatus.off().publish()
            #endif
            completionHandler()
        }
    }

    override func handleAppMessage(_ messageData: Data, completionHandler: ((Data?) -> Void)?) {
        queue.async {
            guard messageData == Data("stats".utf8), let meter = self.meter, let engine = self.running else {
                completionHandler?(nil)
                return
            }
            meter.sample()
            #if MIMO_WAN_LAB
            var report = WANResources.snapshot()
            report["up"] = meter.up
            report["down"] = meter.down
            report["engine"] = engine.rawValue
            #else
            let mem = ProcessMemory.snapshot()
            var report: [String:Any] = ["up":meter.up, "down":meter.down, "engine":engine.rawValue,
                                       "footprint":mem.current, "peak":mem.peak]
            #endif
            #if MIMO_TUN_LAB || MIMO_WAN_LAB
            report["interface"] = meter.name
            #endif
            completionHandler?(try? JSONSerialization.data(withJSONObject:report))
        }
    }

    private static func settings() -> NEPacketTunnelNetworkSettings {
        // This is the virtual point-to-point peer. The selected core chooses the upstream separately.
        let settings = NEPacketTunnelNetworkSettings(tunnelRemoteAddress: "198.18.0.2")
        settings.mtu = NSNumber(value: TunnelPlan.mtu)
        let v4 = NEIPv4Settings(addresses: [address], subnetMasks: ["255.255.255.252"])
        #if MIMO_TUN_LAB
        // The device test build owns exactly one documentation address. Leave DNS and IPv6 alone.
        v4.includedRoutes = [NEIPv4Route(destinationAddress:"192.0.2.77",subnetMask:"255.255.255.255")]
        settings.ipv4Settings = v4
        #else
        v4.includedRoutes = [.default()]
        settings.ipv4Settings = v4
        let v6 = NEIPv6Settings(addresses: ["fd5c:1c55:74c2::1"], networkPrefixLengths: [64])
        v6.includedRoutes = [.default()]
        settings.ipv6Settings = v6
        let dns = NEDNSSettings(servers: ["1.1.1.1", "1.0.0.1"])
        dns.matchDomains = [""]
        settings.dnsSettings = dns
        #endif
        return settings
    }

    // Follow XTLS/Xray-core proxy/tun's iOS descriptor contract. Check the name
    // against our assigned IPv4 address. NetworkExtension retains ownership and
    // the core borrows or duplicates the descriptor. Never close it or also read packetFlow.
    private static func utun() -> (Int32, String)? {
        var head: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&head) == 0 else { return nil }
        defer { freeifaddrs(head) }
        var item = head
        while let entry = item?.pointee {
            item = entry.ifa_next
            guard let addr = entry.ifa_addr, addr.pointee.sa_family == AF_INET else { continue }
            let name = String(cString: entry.ifa_name)
            guard name.hasPrefix("utun"),
                  addr.withMemoryRebound(to: sockaddr_in.self, capacity: 1, {
                      $0.pointee.sin_addr.s_addr == inet_addr(address)
                  }) else { continue }
            let sysprotoControl: Int32 = 2, utunOptIfName: Int32 = 2
            var buffer = [CChar](repeating: 0, count: Int(IFNAMSIZ))
            for fd in Int32(3)..<max(4, min(getdtablesize(),4096)) {
                var size = socklen_t(buffer.count)
                if getsockopt(fd, sysprotoControl, utunOptIfName, &buffer, &size) == 0,
                   buffer.contains(0), String(cString: buffer) == name { return (fd, name) }
            }
        }
        return nil
    }
}

private final class Meter {
    let name: String
    private let baseline: (up: UInt64, down: UInt64)?
    private var last: (UInt32, UInt32)?
    private(set) var up: UInt64 = 0
    private(set) var down: UInt64 = 0

    init(name: String) {
        self.name = name
        baseline = Self.read(name)
        if baseline == nil { sample() }
    }

    // Ask Darwin for only this interface's 64-bit counters on demand.
    private static func read(_ name: String) -> (up: UInt64, down: UInt64)? {
        let index = if_nametoindex(name)
        guard index > 0, let i = Int32(exactly: index) else { return nil }
        var mib: [Int32] = [CTL_NET, PF_ROUTE, 0, AF_UNSPEC, NET_RT_IFLIST2, i]
        let count = u_int(mib.count)
        var length = 0
        let minSize = MemoryLayout<if_msghdr2>.size
        guard sysctl(&mib, count, nil, &length, nil, 0) == 0,
              (minSize...65536).contains(length) else { return nil }
        let raw = UnsafeMutableRawPointer.allocate(byteCount: length, alignment: MemoryLayout<if_msghdr2>.alignment)
        defer { raw.deallocate() }
        guard sysctl(&mib, count, raw, &length, nil, 0) == 0, length >= minSize else { return nil }
        let head = raw.load(as: if_msghdr2.self)
        guard head.ifm_index == index, head.ifm_msglen >= minSize else { return nil }
        return (head.ifm_data.ifi_obytes, head.ifm_data.ifi_ibytes)
    }

    func sample() {
        if let baseline {
            guard let now = Self.read(name), now.up >= baseline.up, now.down >= baseline.down else { return }
            up = now.up - baseline.up
            down = now.down - baseline.down
            return
        }
        // Fallback for environments where the routing MIB is unavailable.
        var head: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&head) == 0 else { return }
        defer { freeifaddrs(head) }
        var item = head
        while let entry = item?.pointee {
            item = entry.ifa_next
            guard let addr = entry.ifa_addr, addr.pointee.sa_family == AF_LINK,
                  String(cString: entry.ifa_name) == name, let data = entry.ifa_data else { continue }
            let stats = data.assumingMemoryBound(to: if_data.self).pointee
            if let last {
                up += UInt64(stats.ifi_obytes &- last.0)
                down += UInt64(stats.ifi_ibytes &- last.1)
            }
            last = (stats.ifi_obytes, stats.ifi_ibytes)
            return
        }
    }
}
