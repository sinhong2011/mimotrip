import SwiftUI
import Foundation
import UIKit
import Network
import NetworkExtension
import Darwin

@MainActor
struct ConnectionCheck: View {
    @EnvironmentObject private var app: Client
    @Environment(\.scenePhase) private var phase
    @State private var run: UUID?
    @State private var task: Task<Void, Never>?
    @State private var session: URLSession?
    @State private var monitor: NWPathMonitor?
    @State private var path: Network.NWPath?
    @State private var routes: [String: String] = [:]
    @State private var current: CheckTarget?
    @State private var results: [CheckTarget: CheckResult] = [:]
    @State private var reveal: UUID?
    @State private var notice: String?

    private var ready: Bool {
        app.connected && !app.busy && phase == .active && app.library.mode != .direct
    }
    private var running: Bool { current != nil }
    private var hasAddress: Bool { results.values.contains { $0.address != nil } }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                intro
                if let notice {
                    Label(notice, systemImage: "info.circle")
                        .font(.subheadline).foregroundStyle(Color.lavender)
                }
                if ready && run != nil {
                    observations
                    routeCard
                }
                interpretation
            }
            .frame(maxWidth: 590).padding(18).frame(maxWidth: .infinity)
        }
        .background(Color.night).navigationTitle("出口診斷")
        .onDisappear { reset() }
        .onChange(of: phase) { _, next in if next != .active { reset() } }
        .onChange(of: app.connected) { _, _ in reset() }
        .onChange(of: app.since) { _, _ in reset() }
        .onChange(of: app.library.selected) { _, _ in reset() }
        .onChange(of: app.library.mode) { _, _ in reset() }
        .onChange(of: app.engine) { _, _ in reset() }
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.willResignActiveNotification)) { _ in reset() }
        .onReceive(NotificationCenter.default.publisher(for: .NEVPNStatusDidChange)) { _ in reset() }
        .task(id: reveal) {
            guard let id = reveal else { return }
            do { try await Task.sleep(for: .seconds(8)) } catch { return }
            if reveal == id { reveal = nil }
        }
    }

    private var intro: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 12) {
                Image(systemName: "network").font(.title2)
                    .foregroundStyle(Color.lavender).frame(width: 48, height: 48)
                    .background(Color.lavender.opacity(0.13), in: Circle())
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    Text("單次 HTTPS 測試").font(.headline).foregroundStyle(.white)
                    Text("VPN \(app.headline) · \(app.library.mode.title)")
                        .font(.subheadline).foregroundStyle(app.connected ? Color.jade : Color.mist)
                }
            }
            Text("按下測試後，最多向下列三個站點各送出一次 HTTPS 請求，可能使用行動數據。站點可見這次的來源 IP 與一般請求標頭。")
            ForEach(CheckTarget.allCases, id: \.self) { target in
                LabeledContent {
                    Text(verbatim: target.host).monospaced().foregroundStyle(Color.white)
                } label: {
                    Text(target.title)
                }.font(.footnote)
            }
            Divider()
            Text("不傳送節點設定或訂閱網址。出口位址預設遮罩，結果完成 30 秒後清除，不儲存歷史。")
            if !app.connected {
                Text("請先連上 MimoTrip VPN。").foregroundStyle(Color.lavender)
            } else if app.library.mode == .direct {
                Text("直連模式不測試出口，請改用全域或規則模式。").foregroundStyle(Color.lavender)
            } else if app.library.mode == .rule {
                Label("分流規則可能讓測試站點直連，站點可能看見原始 IP。", systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.orange)
            }
            if running {
                Button { reset(MLS("已取消並清除本次結果。")) } label: {
                    Label("取消測試", systemImage: "stop.circle").frame(maxWidth: .infinity).spotlight()
                }
            } else {
                Button(action: start) {
                    Label(run == nil ? MLS("開始一次測試") : MLS("重新測試"), systemImage: "play.fill")
                        .frame(maxWidth: .infinity).spotlight()
                }.disabled(!ready).opacity(ready ? 1 : 0.5)
            }
        }
        .font(.footnote).foregroundStyle(Color.mist).lineSpacing(3)
        .buttonStyle(.plain).panel()
    }

    private var observations: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text("本次回應").font(.headline)
                Spacer()
                Button("清除") { reset() }.font(.subheadline.bold()).foregroundStyle(Color.lavender)
            }
            ForEach(CheckTarget.allCases, id: \.self) { target in
                Divider()
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Text(target.title).font(.subheadline.bold())
                        Spacer()
                        if current == target {
                            ProgressView().tint(Color.lavender).controlSize(.small)
                        } else if let ms = results[target]?.ms {
                            Text("\(ms) ms").monospacedDigit().font(.subheadline.weight(.medium))
                        }
                    }
                    if let item = results[target] {
                        Text(verbatim: (reveal != nil ? item.address : nil) ?? item.summary)
                            .font(.system(.body, design: .monospaced, weight: .medium))
                            .foregroundStyle(item.success ? Color.jade : Color.mist)
                            .privacySensitive().textSelection(.disabled)
                    } else {
                        Text(current == target ? MLS("等待回應") : running ? MLS("等待測試") : MLS("未送出"))
                            .font(.subheadline).foregroundStyle(Color.mist)
                    }
                }.accessibilityElement(children: .combine)
            }
            if hasAddress && !running {
                Button { reveal = reveal == nil ? UUID() : nil } label: {
                    Label(reveal == nil ? MLS("顯示完整 IP 8 秒") : MLS("立即遮罩"),
                          systemImage: reveal == nil ? "eye" : "eye.slash")
                        .font(.subheadline.bold()).frame(minHeight: 44)
                }.foregroundStyle(Color.lavender)
                Text("請留意周圍環境，避免截圖或錄影。").font(.footnote).foregroundStyle(Color.mist)
            }
        }.panel()
    }

    private var routeCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            Label("本機路由", systemImage: "arrow.triangle.branch").font(.headline)
            route("v4", "IPv4 · 8.8.8.8")
            route("v6", "IPv6 · 2606:4700:4700::1111")
            route("dns1", "DNS · 1.1.1.1")
            route("dns2", "DNS · 1.0.0.1")
            Text("查看系統為這些 UDP 目的地選用的來源位址，不送出 DNS 查詢。符合通道位址只代表當下的路由線索。")
                .font(.footnote).foregroundStyle(Color.mist)
        }.panel()
    }

    private func route(_ key: String, _ label: String) -> some View {
        let value = routes[key] ?? "unknown"
        let name: String = switch value {
        case "tun": MLS("符合通道")
        case "other": MLS("其他來源")
        case "unreachable": MLS("無路由")
        default: MLS("無法判定")
        }
        return LabeledContent(label) {
            Text(name).foregroundStyle(value == "tun" ? Color.jade : Color.mist)
        }.font(.footnote).monospacedDigit()
    }

    private var interpretation: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label("怎麼看結果", systemImage: "questionmark.circle").font(.subheadline.bold())
            Text("節點列表只測 TCP 握手。這裡顯示各次 HTTPS 請求耗時，可能包含 DNS、連線及 TLS 協商。204 表示該站按預期回應。")
            Text("出口是各站觀察到的來源位址。IPv6 未取得也可能是站點或網路限制。無法據此判定實際代理節點、所有流量路徑或 DNS 是否外洩。")
        }.font(.footnote).foregroundStyle(Color.mist).lineSpacing(3).padding(.horizontal, 5)
    }

    private func reset(_ message: String? = nil) {
        run = nil
        task?.cancel()
        task = nil
        session?.invalidateAndCancel()
        session = nil
        monitor?.cancel()
        monitor = nil
        path = nil
        reveal = nil
        routes = [:]
        results = [:]
        current = nil
        notice = message
    }

    private func start() {
        guard ready, !running, UIApplication.shared.applicationState == .active else { return }
        reset()
        let id = UUID()
        run = id
        current = .status
        let watcher = NWPathMonitor()
        monitor = watcher
        watcher.pathUpdateHandler = { next in
            Task { @MainActor in
                guard run == id else { return }
                if let path, path != next {
                    reset(MLS("網路路徑已改變，請重新測試。"))
                } else {
                    path = next
                }
            }
        }
        watcher.start(queue: .main)
        task = Task { @MainActor in
            await measure(id)
            guard run == id, !Task.isCancelled else { return }
            current = nil
            do { try await Task.sleep(for: .seconds(30)) } catch { return }
            if run == id { reset(MLS("本次結果已清除。")) }
        }
    }

    private func measure(_ id: UUID) async {
        guard run == id, !Task.isCancelled else { return }
        for target in CheckTarget.allCases {
            guard run == id, !Task.isCancelled else { return }
            guard ready, UIApplication.shared.applicationState == .active else { reset(); return }
            let local = WANRoute.routes()
            guard routes.isEmpty || local == routes else { reset(MLS("路由已改變，請重新測試。")); return }
            routes = local
            guard local["dns1"] == "tun", local["dns2"] == "tun", local["v4"] == "tun",
                  local["v6"] == "tun" || local["v6"] == "unreachable" else {
                notice = MLS("無法確認預期的通道路由，未送出外部請求。")
                return
            }
            if target == .v6 && local["v6"] != "tun" {
                results[target] = CheckResult(MLS("缺少 IPv6 路由，略過"))
                continue
            }
            current = target
            let transport = CheckTarget.makeSession()
            session = transport
            let item = await target.request(transport)
            transport.invalidateAndCancel()
            guard run == id, !Task.isCancelled else { return }
            session = nil
            guard ready, UIApplication.shared.applicationState == .active,
                  local == WANRoute.routes() else { reset(MLS("連線狀態已改變，結果已清除。")); return }
            results[target] = item
        }
    }
}

private struct CheckResult: Sendable {
    let summary: String
    let ms: Int?
    let address: String?
    let success: Bool
    init(_ summary: String, ms: Int? = nil, address: String? = nil, success: Bool = false) {
        self.summary = summary
        self.ms = ms
        self.address = address
        self.success = success
    }
}

private enum CheckTarget: CaseIterable, Sendable {
    case status, v4, v6
    var title: String {
        switch self { case .status: "HTTPS 204"; case .v4: MLS("IPv4 出口"); case .v6: MLS("IPv6 出口") }
    }
    var host: String {
        switch self { case .status: "www.gstatic.com"; case .v4: "api.ipify.org"; case .v6: "api6.ipify.org" }
    }

    static func makeSession() -> URLSession {
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil
        config.httpCookieStorage = nil
        config.httpShouldSetCookies = false
        config.urlCredentialStorage = nil
        config.requestCachePolicy = .reloadIgnoringLocalAndRemoteCacheData
        config.waitsForConnectivity = false
        config.timeoutIntervalForRequest = 5
        config.timeoutIntervalForResource = 8
        return URLSession(configuration: config, delegate: CheckRedirectGuard(), delegateQueue: nil)
    }

    func request(_ session: URLSession) async -> CheckResult {
        let path = self == .status ? "/generate_204" : "/"
        guard !Task.isCancelled, let url = URL(string: "https://" + host + path) else {
            return CheckResult(MLS("未送出"))
        }
        var request = URLRequest(url: url)
        request.setValue("no-cache, no-store", forHTTPHeaderField: "Cache-Control")
        request.setValue("identity", forHTTPHeaderField: "Accept-Encoding")
        request.setValue("text/plain", forHTTPHeaderField: "Accept")
        request.setValue("MimoTrip", forHTTPHeaderField: "User-Agent")
        let start = DispatchTime.now().uptimeNanoseconds
        func elapsed() -> Int { max(1, Int((DispatchTime.now().uptimeNanoseconds - start) / 1_000_000)) }
        do {
            let (stream, response) = try await session.bytes(for: request)
            guard let http = response as? HTTPURLResponse, http.url == url else {
                return CheckResult(MLS("無法辨識回應"))
            }
            guard http.statusCode == (self == .status ? 204 : 200) else {
                return CheckResult(MLS("非預期 HTTP %d", http.statusCode), ms: elapsed())
            }
            if self == .status { return CheckResult("HTTP 204", ms: elapsed(), success: true) }
            guard http.expectedContentLength <= 64 else { return CheckResult(MLS("回應過大")) }
            var bytes = [UInt8]()
            for try await byte in stream {
                guard !Task.isCancelled, bytes.count < 64, byte > 0, byte < 128 else {
                    return CheckResult(MLS("回應格式異常"))
                }
                bytes.append(byte)
            }
            let literal = String(decoding: bytes, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            guard let mask = masked(literal) else { return CheckResult(MLS("無法確認位址類型")) }
            return CheckResult(mask, ms: elapsed(), address: literal, success: true)
        } catch let error as URLError {
            switch error.code {
            case .timedOut: return CheckResult(MLS("請求逾時"))
            case .cannotFindHost, .dnsLookupFailed: return CheckResult(MLS("無法解析站點"))
            case .secureConnectionFailed, .serverCertificateUntrusted, .serverCertificateHasBadDate,
                 .serverCertificateHasUnknownRoot, .serverCertificateNotYetValid:
                return CheckResult(MLS("TLS 連線失敗"))
            default: return CheckResult(MLS("未取得回應"))
            }
        } catch { return CheckResult(MLS("未取得回應")) }
    }

    private func masked(_ literal: String) -> String? {
        guard (1...45).contains(literal.utf8.count) else { return nil }
        var bytes = [UInt8](repeating: 0, count: self == .v4 ? 4 : 16)
        let valid = bytes.withUnsafeMutableBytes {
            inet_pton(self == .v4 ? AF_INET : AF_INET6, literal, $0.baseAddress!)
        }
        guard valid == 1 else { return nil }
        if self == .v4 { return "\(bytes[0]).\(bytes[1]).•••.•••" }
        guard !bytes.prefix(10).allSatisfy({ $0 == 0 }) || bytes[10] != 255 || bytes[11] != 255 else { return nil }
        return String(format: "%x:%x:••••:…", Int(bytes[0]) * 256 + Int(bytes[1]), Int(bytes[2]) * 256 + Int(bytes[3]))
    }
}

private final class CheckRedirectGuard: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
                    completionHandler: @escaping @Sendable (URLRequest?) -> Void) { completionHandler(nil) }
}
