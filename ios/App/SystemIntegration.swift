import ActivityKit
import AppIntents
import SwiftUI
import WidgetKit

/// Navigation only. External URLs cannot supply a node, start a tunnel, read
/// the clipboard, or open the camera. A pending editor is never discarded.
enum MimoPage: String, AppEnum {
    case home, nodes, add, traffic, tools
    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "MimoTrip 頁面")
    static let caseDisplayRepresentations: [MimoPage: DisplayRepresentation] = [
        .home: "連線總覽", .nodes: "代理節點", .add: "匯入節點", .traffic: "流量趨勢", .tools: "工具與設定"
    ]
    init?(link: URL) {
        guard let page = Self.allCases.first(where: { link.absoluteString == "mimotrip://" + $0.rawValue }) else { return nil }
        self = page
    }
}

@MainActor
final class QuickOpen: ObservableObject {
    static let shared = QuickOpen()
    @Published var pending: MimoPage?
}

struct OpenMimoPage: AppIntent {
    static let title: LocalizedStringResource = "開啟 MimoTrip 頁面"
    static let description = IntentDescription("前往節點、匯入、總覽、流量或工具。連線需要在 App 內確認。")
    static var openAppWhenRun: Bool { true }
    @Parameter(title: "頁面") var page: MimoPage
    static var parameterSummary: some ParameterSummary { Summary("開啟 \(\.$page)") }
    init() {}
    init(_ page: MimoPage) { self.page = page }
    @MainActor
    func perform() async throws -> some IntentResult {
        QuickOpen.shared.pending = page
        return .result()
    }
}

struct MimoShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(intent: OpenMimoPage(.nodes),
                    phrases: ["開啟 \(.applicationName) 節點", "Open nodes in \(.applicationName)"],
                    shortTitle: "代理節點", systemImageName: "globe")
        AppShortcut(intent: OpenMimoPage(.add),
                    phrases: ["在 \(.applicationName) 匯入節點", "Import in \(.applicationName)"],
                    shortTitle: "匯入節點", systemImageName: "qrcode.viewfinder")
        AppShortcut(intent: OpenMimoPage(.traffic),
                    phrases: ["查看 \(.applicationName) 流量", "Show traffic in \(.applicationName)"],
                    shortTitle: "流量趨勢", systemImageName: "chart.bar.fill")
    }
}

@MainActor
final class SystemStatus {
    static let preference = "showConnectionActivity"
    private var lastDisplay: ConnectionStatus?
    private var lastMeter = Date.distantPast
    private var recent: (since: Date, traffic: ConnectionStatus.Traffic)?
    private var requested: Date?
    private var task: Task<Void, Never>?

    func refresh(connected: Date?, stats: (UInt64, UInt64)? = nil, force: Bool = false) {
        #if DEBUG && targetEnvironment(simulator)
        // The presentation fixture runs without a tunnel. Do not reconcile it as a disconnection.
        if ProcessInfo.processInfo.arguments.contains("--ui-live") { return }
        #endif
        let now = Date()
        let stored = ConnectionStatus.latest()
        var view = ConnectionStatus.off(at: now)
        if stats == nil || recent?.since != connected { recent = nil }
        if let connected {
            // Only use the extension's fields for the current session. A saved
            // preference in the app may no longer match the running tunnel.
            let same = stored?.since.map { abs($0.timeIntervalSince(connected)) < 30 } == true
            view = ConnectionStatus(since: connected, core: same ? stored?.core : nil,
                                    mode: same ? stored?.mode : nil, checked: now)
            if let stats, let sample = recent?.traffic,
               sample.up == stats.0, sample.down == stats.1, now.timeIntervalSince(sample.sampled) <= 3 {
                view.traffic = sample
            }
        }
        let changed = lastDisplay?.since != view.since || lastDisplay?.core != view.core ||
            lastDisplay?.mode != view.mode || lastDisplay == nil ||
            (lastDisplay?.traffic == nil) != (view.traffic == nil)
        if changed || force || (lastDisplay.map { now.timeIntervalSince($0.checked) >= 300 } ?? true) {
            if view.publish() { WidgetCenter.shared.reloadTimelines(ofKind: ConnectionStatus.kind) }
            lastDisplay = view
        }
        if !changed && !force && now.timeIntervalSince(lastMeter) < 30 { return }
        lastMeter = now
        task?.cancel()
        task = Task { await reconcile(view) }
    }

    func sample(since: Date?, up: UInt64, down: UInt64) {
        guard let since else { return }
        let now = Date()
        let previous = recent?.since == since ? recent?.traffic : nil
        let point = ConnectionStatus.Traffic(up: up, down: down, at: now, previous: previous)
        recent = (since, point)
        // Reuse the opt-in graph measurements. Avoid a keychain read, WidgetKit
        // reload and ActivityKit update on each individual one-second sample.
        let elapsed = now.timeIntervalSince(lastMeter)
        let firstRates = lastDisplay?.traffic == nil && point.downRate != nil
        guard firstRates || elapsed >= 300 ||
              (elapsed >= 30 && UserDefaults.standard.bool(forKey: Self.preference)) else { return }
        refresh(connected: since, stats: (up, down))
    }

    private func reconcile(_ view: ConnectionStatus) async {
        let enabled = UserDefaults.standard.bool(forKey: Self.preference) && ActivityAuthorizationInfo().areActivitiesEnabled
        let since = enabled ? view.since : nil
        var current: Activity<MimoActivity>?
        for item in Activity<MimoActivity>.activities {
            guard !Task.isCancelled else { return }
            if current == nil, item.attributes.since == since, item.attributes.core == view.core,
               item.attributes.mode == view.mode, [.active, .stale].contains(item.activityState) {
                current = item
            } else {
                await item.end(nil, dismissalPolicy: .immediate)
            }
        }
        guard !Task.isCancelled else { return }
        guard let since else { requested = nil; return }
        let content = ActivityContent(state: MimoActivity.ContentState(checked: view.checked,
                                                                       traffic: view.recentTraffic(at: view.checked)),
                                      staleDate: view.expiry)
        if let current {
            requested = since
            await current.update(content)
        } else if requested != since && UIApplication.shared.applicationState == .active {
            // Respect a user's dismissal for the rest of this session.
            let attributes = MimoActivity(since: since, core: view.core, mode: view.mode)
            if (try? Activity.request(attributes: attributes, content: content, pushType: nil)) != nil {
                requested = since
            }
        }
    }
}

struct SystemSettings: View {
    @EnvironmentObject private var app: Client
    @Environment(\.scenePhase) private var phase
    @AppStorage(SystemStatus.preference) private var live = false
    @State private var authorized = ActivityAuthorizationInfo().areActivitiesEnabled
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Toggle(isOn: $live) {
                Label("鎖定畫面與動態島", systemImage: "waveform.path.ecg").font(.headline)
            }.tint(.lavender)
            Text("連線時顯示核心、模式與計時。開啟即時流量圖表後，也會顯示前景取樣的上下載總計和速率。取樣時間以畫面標示為準。")
                .font(.footnote).foregroundStyle(Color.mist)
            if live && !authorized, let url = URL(string: UIApplication.openSettingsURLString) {
                Link("到系統設定開啟即時動態", destination: url).font(.footnote.bold())
            }
            Divider()
            Label("小工具與捷徑", systemImage: "square.grid.2x2").font(.headline)
            Text("主畫面小工具會顯示連線摘要及已啟用的流量取樣，不會取得節點或憑證。系統更新可能延遲，15 分鐘未確認會顯示「待確認」。可用「捷徑」開啟節點、匯入或流量頁面。")
                .font(.footnote).foregroundStyle(Color.mist)
        }.panel(16)
        .onChange(of: live) { _, _ in app.refreshSystemStatus(force: true) }
        .onChange(of: phase) { _, _ in authorized = ActivityAuthorizationInfo().areActivitiesEnabled }
    }
}

#if DEBUG && targetEnvironment(simulator)
enum LiveFixture {
    @MainActor static func show() async {
        let now = Date()
        let start = now.addingTimeInterval(-226)
        for item in Activity<MimoActivity>.activities {
            await item.end(nil, dismissalPolicy: .immediate)
        }
        let previous = ConnectionStatus.Traffic(up: 144000, down: 6320000, at: now.addingTimeInterval(-1))
        let traffic = ConnectionStatus.Traffic(up: 160000, down: 6810000, at: now, previous: previous)
        let content = ActivityContent(state: MimoActivity.ContentState(checked: now, traffic: traffic),
                                      staleDate: now.addingTimeInterval(45))
        let attrs = MimoActivity(since: start, core: .lite, mode: .proxy)
        guard let item = try? Activity.request(attributes: attrs, content: content, pushType: nil) else { return }
        Task {
            try? await Task.sleep(for: .seconds(30))
            await item.end(nil, dismissalPolicy: .immediate)
        }
    }
}
#endif
