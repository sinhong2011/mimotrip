import SwiftUI

extension Color {
    static let night = Color(red: 0.071, green: 0.075, blue: 0.106)
    static let plate = Color(red: 0.107, green: 0.11, blue: 0.15)
    static let lavender = Color(red: 0.702, green: 0.667, blue: 1)
    static let jade = Color(red: 0.435, green: 0.87, blue: 0.76)
    static let mist = Color(red: 0.68, green: 0.68, blue: 0.77)
}
extension View {
    func panel(_ padding: CGFloat = 18) -> some View {
        self.padding(padding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.plate, in: RoundedRectangle(cornerRadius: 24))
            .overlay(RoundedRectangle(cornerRadius: 24).stroke(.white.opacity(0.075),lineWidth:1))
    }
    func spotlight() -> some View {
        self.font(.subheadline.bold()).padding(.horizontal,18).frame(minHeight:44)
            .background(Color.lavender,in:Capsule()).foregroundStyle(Color.night)
    }
}

enum SectionID: Int, Identifiable, CaseIterable {
    case home, nodes, trends, tools
    var id: Int { rawValue }
    var title: String { [MLS("總覽"),MLS("節點"),MLS("流量"),MLS("工具")][rawValue] }
    var symbol: String { ["square.grid.2x2.fill","globe","chart.bar.fill","square.grid.3x3.square"][rawValue] }
    var name: String { [MLS("連線總覽"),MLS("代理節點"),MLS("流量趨勢"),MLS("工具與設定")][rawValue] }
}
enum Panel: String, Identifiable {
    case add, rules, inspector, map, privacy, check, vpn, config
    var id: String { rawValue }
}

@main
struct MimoTripApp: App {
    @StateObject private var client = Client()
    var body: some Scene {
        WindowGroup {
            #if MIMO_WAN_LAB
            WANLab()
            #elseif MIMO_TUN_LAB
            TunnelLab()
            #elseif MIMO_BENCH
            EngineBenchmark()
            #else
            MainView().environmentObject(client)
                .preferredColorScheme(.dark).tint(.lavender)
            #endif
        }
    }
}

struct MainView: View {
    @EnvironmentObject var app: Client
    @Environment(\.horizontalSizeClass) private var horizontal
    @Environment(\.scenePhase) private var phase
    @ObservedObject private var quick = QuickOpen.shared
    @State private var loaded = false
    @State var tab: SectionID = .home
    @State var sheet: Panel?
    @State var draft = ""
    @State private var deleting = false
    @State private var nextSheet: Panel?
    @State private var incomingRules: RuleGroupModel.Shared?
    @State private var scanning = false
    @State private var scannedLink: String?
    @State private var pendingFile: String?
    @State private var fileRead: Task<Void, Never>?
    @State private var fileSource = false
    @State private var showImporter = false
    @State private var menu: NavigationSplitViewVisibility = .all
    private var regular: Bool { horizontal == .regular }
    private var monitor: Bool { app.connected && app.metered && phase == .active }
    var body: some View {
        Group {
            if regular {
                NavigationSplitView(columnVisibility: $menu) {
                    List {
                        HStack(spacing:12) {
                            Image(systemName:"paperplane.fill").foregroundStyle(Color.lavender).font(.title)
                            Text("MimoTrip").font(.title2.bold())
                        }.padding(.vertical,14)
                        ForEach(SectionID.allCases) { item in
                            let selected = tab == item
                            let shape = RoundedRectangle(cornerRadius: 15, style: .continuous)
                            Button {
                                withAnimation(.easeOut(duration: 0.16)) { tab = item }
                            } label: {
                                HStack(spacing:12) {
                                    Image(systemName:item.symbol)
                                        .symbolVariant(selected ? .fill : .none).frame(width:24)
                                    Text(item.name).font(.body.weight(selected ? .semibold : .medium))
                                    Spacer(minLength:0)
                                }
                                .foregroundStyle(selected ? Color.lavender : Color.white.opacity(0.87))
                                .padding(.horizontal,14).frame(minHeight:48)
                                .background(selected ? Color.lavender.opacity(0.17) : .clear,in:shape)
                                .overlay(shape.strokeBorder(Color.lavender.opacity(selected ? 0.20 : 0)))
                                .contentShape(shape)
                            }.buttonStyle(.plain)
                            .accessibilityAddTraits(selected ? .isSelected : [])
                            .listRowInsets(EdgeInsets(top:3,leading:8,bottom:3,trailing:8))
                            .listRowSeparator(.hidden).listRowBackground(Color.clear)
                        }
                        Section("網路工具") {
                            sideButton(MLS("路線地圖"),"map",.map)
                            sideButton(MLS("規則分流"),"arrow.triangle.branch",.rules)
                            sideButton(MLS("請求檢視"),"list.bullet.rectangle",.inspector)
                        }
                    }
                    .listStyle(.sidebar).scrollContentBackground(.hidden).background(Color.plate)
                    .navigationSplitViewColumnWidth(min:210,ideal:242,max:285)
                    .toolbar {
                        ToolbarItem(placement: .topBarLeading) {
                            if menu != .detailOnly { scanButton }
                        }
                    }
                } detail: { page(tab) }
                .navigationSplitViewStyle(.balanced)
            } else {
                TabView(selection:$tab) {
                    ForEach(SectionID.allCases) { item in
                        NavigationStack { page(item) }
                            .tabItem { Label(item.title,systemImage:item.symbol) }
                            .tag(item)
                    }
                }
            }
        }
        .sheet(isPresented: $scanning, onDismiss: {
            guard showImporter else { return }
            showImporter = false
            // A home scan has already dismissed the camera. Present a valid
            // group directly instead of dismissing the importer during onAppear.
            if let value = scannedLink, let rules = try? RuleGroupModel.Shared.decode(value) {
                scannedLink = nil
                draft = ""
                incomingRules = rules
                sheet = .rules
            } else {
                sheet = .add
            }
        }) {
            ImportScanner(openImporter: { showImporter = true }) { value in
                scannedLink = value
                showImporter = true
                scanning = false
            }.presentationBackground(Color.night)
        }
        .sheet(item:$sheet,onDismiss:{
            scannedLink = nil
            fileSource = false
            if let target = nextSheet { nextSheet = nil; sheet = target }
            else { incomingRules = nil; dispatchPage() }
        }) { panel in
            NavigationStack {
                Group {
                    switch panel {
                    case .add:
                        ImportView(quickScan: $scannedLink, quickSource: fileSource ? MLS("檔案") : MLS("相機"), reviewRules: { rules in
                            draft = ""
                            incomingRules = rules
                            nextSheet = .rules
                            sheet = nil
                        }) { tab = .home }
                    case .rules:
                        RulesEditor(initial:app.library.rules,draft:draft,incoming:$incomingRules) { updated in
                            guard !app.locked else { app.message = MLS("請先中斷 VPN 再調整規則。"); return }
                            app.library.rules = updated
                            app.library.mode = .rule
                            app.dirty = true
                        }
                    case .inspector:
                        HARInspector { rule in
                            guard !app.locked else { app.message = MLS("請先中斷 VPN，再從請求建立規則。"); sheet = nil; return }
                            draft = rule
                            nextSheet = .rules
                            sheet = nil
                        }
                    case .map: MapContent().navigationTitle("路線地圖")
                    case .config: ConfigExport()
                    case .privacy: AboutView()
                    case .check: ConnectionCheck()
                    case .vpn:
                        let mode = app.library.mode
                        VPNDisclosure(mode: mode) { remember in
                            sheet = nil
                            Task { await app.connectAfterDisclosure(.confirmed(mode, remember: remember)) }
                        }
                    }
                }.toolbar {
                    if panel != .rules {
                        ToolbarItem(placement:.cancellationAction) {
                            Button(panel == .vpn ? MLS("取消") : MLS("關閉")) { sheet = nil }
                        }
                    }
                }.navigationBarTitleDisplayMode(.inline)
            }.presentationBackground(Color.night)
        }
        .alert("MimoTrip", isPresented:Binding(get:{ app.message != nil && sheet == nil }, set:{ if !$0 {app.message=nil} })) {
            Button("知道了",role:.cancel) { }
        } message: { Text(app.message ?? "") }
        .confirmationDialog("刪除節點、規則和鑰匙圈副本？",isPresented:$deleting,titleVisibility:.visible) {
            Button("清除資料",role:.destructive) { app.forget() }
        }
        .task {
            await app.restore()
            loaded = true
            #if DEBUG && targetEnvironment(simulator)
            if ProcessInfo.processInfo.arguments.contains("--ui-live") {
                try? await Task.sleep(for: .seconds(1))
                await LiveFixture.show()
            }
            #endif
            dispatchPage()
        }
        .onOpenURL { url in
            if url.isFileURL {
                guard url.pathExtension.lowercased() == "mimoconfig" else { return }
                fileRead?.cancel()
                fileRead = Task {
                    do {
                        let text = try await ImportSource.readFile(url)
                            .trimmingCharacters(in: .whitespacesAndNewlines)
                        guard !Task.isCancelled else { return }
                        guard ConfigFrames.recognizes(text) else {
                            app.message = MLS("無效的加密設定碼。")
                            return
                        }
                        pendingFile = text
                        dispatchPage()
                    } catch {
                        guard !Task.isCancelled else { return }
                        app.message = (error as? ImportSource.Failure)?.message ?? MLS("無法開啟檔案。")
                    }
                }
                return
            }
            if let page = MimoPage(link: url) { quick.pending = page; dispatchPage() }
        }
        .onChange(of: quick.pending) { _, _ in dispatchPage() }
        .onChange(of:phase) { _, current in
            if current == .active {
                Task {
                    await app.restore()
                    app.refreshSystemStatus(force: true)
                    dispatchPage()
                }
            }
        }
        .task(id: phase == .active && app.connected) {
            guard phase == .active, app.connected else { return }
            while !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(305)) } catch { return }
                app.refreshSystemStatus()
            }
        }
        .task(id:monitor) {
            guard monitor else { return }
            while !Task.isCancelled {
                app.sample()
                try? await Task.sleep(for:.seconds(1))
            }
        }
        .overlay { if phase != .active { Color.night.ignoresSafeArea().overlay(Image(systemName:"paperplane.fill").font(.largeTitle).foregroundStyle(Color.lavender)) } }
    }
    private func dispatchPage() {
        guard loaded, phase == .active else { return }
        guard sheet == nil, !deleting, !scanning, !showImporter else { return }
        // Let an existing editor finish before presenting a file from Files or AirDrop.
        if let text = pendingFile {
            pendingFile = nil
            quick.pending = nil
            fileSource = true
            scannedLink = text
            sheet = .add
            return
        }
        guard let page = quick.pending else { return }
        quick.pending = nil
        switch page {
        case .home: tab = .home
        case .nodes: tab = .nodes
        case .traffic: tab = .trends
        case .tools: tab = .tools
        case .add:
            tab = .nodes
            sheet = .add
        }
    }
    private func sideButton(_ label:String,_ symbol:String,_ destination:Panel) -> some View {
        Button { draft = ""; sheet = destination } label: {
            Label(label,systemImage:symbol).padding(.vertical,6)
        }.foregroundStyle(Color.mist)
    }
    private var scanButton: some View {
        Button { scanning = true } label: {
            Image(systemName: "qrcode.viewfinder")
                .font(.title3.weight(.semibold))
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .accessibilityLabel("掃描 QR 碼")
        .accessibilityIdentifier("import.quickScan")
        .accessibilityHint("掃描後先預覽節點或規則群組")
    }
    private func pageHeader(_ item:SectionID) -> some View {
        ZStack {
            Text(!regular && item == .home ? "MimoTrip" : item.name)
                .font(.system(.title,design:.rounded,weight:.bold))
                .multilineTextAlignment(.center)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("page.title")
                .padding(.horizontal, item == .home || item == .nodes ? 52 : 0)
                .frame(maxWidth: .infinity, minHeight: 44)
            if item == .home || item == .nodes {
                HStack(spacing: 0) {
                    if !regular || menu == .detailOnly {
                        scanButton.background(Color.lavender.opacity(0.13), in: Circle())
                    }
                    Spacer(minLength: 0)
                    Button { sheet = .add } label: {
                        Image(systemName:"plus").font(.title3.weight(.semibold)).frame(width:44,height:44)
                            .background(Color.lavender.opacity(0.13),in:Circle())
                    }.accessibilityLabel("匯入節點")
                }
            }
        }.padding(.bottom,2)
    }
    func page(_ item:SectionID) -> some View {
        Group {
            if item == .nodes && (!app.library.nodes.isEmpty || app.library.url != nil) {
                NodeBrowser(header: pageHeader(item)) { tab = .home }
                    .frame(maxWidth:1020)
            } else {
                ScrollView {
                    VStack(alignment:.leading,spacing:16) {
                        pageHeader(item)
                        #if MIMO_PREVIEW
                        if item == .home {
                            Label("裝置預覽版 · 可管理節點，未包含 VPN 通道",systemImage:"info.circle")
                                .font(.footnote).foregroundStyle(Color.mist)
                        }
                        #endif
                        switch item {
                        case .home: dashboard
                        case .nodes: nodes
                        case .trends: TrafficView()
                        case .tools: tools
                        }
                    }.padding(.horizontal,regular ? 24:18).padding(.top,12).padding(.bottom,36)
                        .frame(maxWidth:1020)
                }
            }
        }
        .scrollDismissesKeyboard(.interactively)
        .background(Color.night.ignoresSafeArea())
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(regular ? .visible : .hidden,for:.navigationBar)
        .keychainSaveInset(item == .home || item == .nodes)
        .id(item)
    }
    @ViewBuilder var dashboard: some View {
        if regular {
            Hero(start:connect)
            HStack(spacing:14) { SpeedCard(upload:true); SpeedCard(upload:false) }
            mode
            HStack(alignment:.top,spacing:14) {
                VStack(spacing:14) { nodeCard; metering }
                VStack(spacing:12) {
                    HStack { Label("路線示意",systemImage:"map"); Spacer(); Image(systemName:"chevron.right") }.font(.subheadline.bold())
                    MimoMap(origin:app.origin, endpoint:app.endpoint).frame(height:168).clipShape(.rect(cornerRadius:16))
                }.panel().onTapGesture { sheet = .map }
            }
            MiniChart()
        } else {
            Hero(start:connect)
            HStack(spacing:12) { SpeedCard(upload:true); SpeedCard(upload:false) }
            mode
            nodeCard
            metering
        }
    }
    func connect() {
        if app.active { app.disconnect(); return }
        guard !app.busy else { return }
        let mode = app.library.mode
        if mode != .direct && app.library.current == nil { sheet = .add }
        else if app.vpnConsent.modes.contains(mode) {
            Task { await app.connectAfterDisclosure(.remembered(mode)) }
        } else { sheet = .vpn }
    }
    var mode: some View {
        VStack(alignment:.leading,spacing:12) {
            HStack {
                Label("分流模式",systemImage:"arrow.triangle.branch").font(.subheadline.weight(.semibold))
                Spacer()
                Button(app.locked ? MLS("分流規則") : MLS("編輯規則")) { draft = ""; sheet = .rules }
                    .font(.footnote).accessibilityIdentifier("routing.open")
            }
            HStack(spacing:6) {
                ForEach(Route.allCases) { m in
                    let selected = app.library.mode == m
                    Button {
                        guard !selected else { return }
                        app.library.mode = m
                        app.dirty = true
                    } label: {
                        HStack(spacing:5) {
                            Image(systemName:m.icon)
                            Text(m.title).lineLimit(1)
                        }.font(.subheadline.weight(.semibold))
                            .frame(maxWidth:.infinity,minHeight:43)
                            .foregroundStyle(selected ? Color.night : Color.mist)
                            .background(selected ? Color.lavender : .white.opacity(0.055), in:RoundedRectangle(cornerRadius:15))
                    }.buttonStyle(.plain).disabled(app.locked)
                }
            }
            if app.library.mode == .rule {
                Label(app.ruleSummary.detail, systemImage: "arrow.turn.down.right")
                    .font(.footnote).foregroundStyle(Color.mist)
                    .accessibilityIdentifier("routing.summary")
            }
            Divider()
            Menu {
                ForEach(Choice.allCases) { value in
                    Button {
                        app.choose(value)
                    } label: {
                        if value == app.engine { Label(value.title,systemImage:"checkmark") }
                        else { Text(value.title) }
                    }
                }
            } label: {
                HStack(spacing:10) {
                    Image(systemName:"cpu").foregroundStyle(Color.jade)
                    Text("代理核心").foregroundStyle(Color.white)
                    Spacer()
                    Text(app.engine == .auto ? app.resolved.map { MLS("自動 · %@", $0.title) } ?? MLS("自動選擇") : app.engine.title)
                        .lineLimit(1).minimumScaleFactor(0.85)
                    Image(systemName:"chevron.up.chevron.down").font(.caption.bold())
                }.font(.subheadline.weight(.medium)).frame(minHeight:36).contentShape(Rectangle())
            }.accessibilityLabel("代理核心").disabled(app.locked)
            if app.active { Text("中斷連線後即可切換模式和核心。").font(.footnote).foregroundStyle(Color.mist) }
        }.panel()
    }
    var nodeCard: some View {
        VStack(spacing:15) {
            HStack(spacing:10) {
                nodePicker
                if let node = app.library.current {
                    NodeQRButton(node: node).accessibilityIdentifier("node.current.share")
                }
            }
            nodeChecks
        }.panel()
    }
    private var nodePicker: some View {
        Button { tab = .nodes } label: {
            HStack(spacing:12) {
                Image(systemName:"globe").foregroundStyle(Color.lavender).font(.title3).frame(width:42,height:42)
                    .background(Color.lavender.opacity(0.12),in:RoundedRectangle(cornerRadius:14))
                VStack(alignment:.leading,spacing:4) {
                    Text("目前節點").font(.caption).foregroundStyle(Color.mist)
                    Text(app.library.current?.name ?? MLS("選擇代理節點")).font(.headline).lineLimit(1).privacySensitive()
                }
                Spacer()
                Image(systemName:"chevron.right").font(.footnote.bold()).foregroundStyle(Color.mist)
            }.contentShape(Rectangle())
        }.buttonStyle(.plain)
    }
    @ViewBuilder private var nodeChecks: some View {
        if app.connected {
            Divider()
            Button { sheet = .check } label: {
                HStack {
                    Label("出口診斷",systemImage:"network")
                    Spacer()
                    Text("HTTPS · IPv4 · IPv6").font(.caption)
                    Image(systemName:"chevron.right").font(.caption)
                }.font(.subheadline.bold()).frame(minHeight: 38)
            }
        } else if let choice = app.library.current, choice.supportsTCPProbe {
            Divider()
            HStack {
                Label("TCP 延遲",systemImage:"waveform.path.ecg").font(.footnote).foregroundStyle(Color.mist)
                Spacer()
                Button(app.probing ? MLS("連線中…") : app.latency ?? MLS("測試延遲")) { app.test() }
                    .font(.subheadline.bold()).disabled(app.locked || app.probing)
            }
        } else if app.library.current != nil {
            Label("此節點使用 UDP。請先連線，再執行出口診斷。", systemImage:"info.circle")
                .font(.footnote).foregroundStyle(Color.mist)
        }
    }
    var metering: some View {
        Toggle(isOn:$app.metered) {
            Label("即時流量圖表",systemImage:"chart.bar.xaxis").font(.subheadline.weight(.semibold))
        }.tint(Color.lavender).panel().onChange(of:app.metered) { _, _ in app.resetCounters(); app.refreshSystemStatus(force: true) }
    }
    var nodes: some View {
        VStack(spacing:18) {
            Image(systemName:"globe.asia.australia").font(.system(size:48)).foregroundStyle(Color.lavender)
            Text("加入第一個節點").font(.title3.bold())
            Text("手動填寫、掃描 QR 碼或貼上分享連結。").font(.callout).foregroundStyle(Color.mist)
            Button { sheet = .add } label: { Label("匯入節點",systemImage:"plus").spotlight() }
        }.frame(maxWidth:.infinity).padding(.vertical,38).panel()
    }
    var tools: some View {
        VStack(spacing:14) {
            KeychainSave()
            VStack(spacing:0) {
                tool("lock.rectangle.stack", MLS("加密分享設定"), MLS("將節點、訂閱及分流規則轉成 QR 碼")) { sheet = .config }
                    .accessibilityIdentifier("config.export")
                Divider()
                tool("network",MLS("出口診斷"),MLS("透過目前通道檢查 HTTPS、IPv4 與 IPv6")) { sheet = .check }
                Divider()
                tool("map",MLS("路線地圖"),MLS("選擇起點和終點，離線查看路線示意")) { sheet = .map }
                Divider()
                tool("list.bullet.rectangle",MLS("請求檢視"),MLS("匯入 HAR、篩選狀態與耗時")) { sheet = .inspector }
                Divider()
                tool("arrow.triangle.branch",MLS("規則分流"),app.ruleSummary.detail) { draft = ""; sheet = .rules }
            }.panel(16)
            VStack(spacing:0) {
                tool("hand.raised",MLS("隱私與授權"),MLS("連線方式、DNS 與開源授權")) { sheet = .privacy }
                Divider()
                HStack(spacing: 14) {
                    Image(systemName: "shield.lefthalf.filled").font(.title3)
                        .foregroundStyle(Color.lavender).frame(width: 28)
                    VStack(alignment: .leading, spacing: 4) {
                        Text("連線前確認").font(.headline)
                        Text(app.vpnConsent.modes.isEmpty ? MLS("每次連線前詢問") :
                             MLS("已略過 · %@", app.vpnConsent.modes.map(\.title).joined(separator: MLS("、"))))
                            .font(.caption).foregroundStyle(Color.mist)
                    }
                    Spacer()
                    if !app.vpnConsent.modes.isEmpty {
                        Button("重設") { app.resetVPNConsent() }
                            .buttonStyle(.bordered).frame(minHeight: 44)
                            .accessibilityLabel("重設連線前確認")
                            .accessibilityIdentifier("vpn.reset")
                    }
                }.padding(.vertical, 12)
            }.panel(16)
            SystemSettings()
            if app.hasProfile || app.saved {
                Button("清除節點、規則和本機副本",role:.destructive) { deleting = true }
                    .padding().disabled(app.locked || app.saving || !app.allowedToSave)
            }
            Text("MimoTrip   ·   " + (Bundle.main.object(forInfoDictionaryKey:"CFBundleShortVersionString") as? String ?? "0.3.0")).foregroundStyle(Color.mist).font(.footnote)
        }
    }
    func tool(_ symbol:String,_ label:String,_ detail:String,action:@escaping ()->Void) -> some View {
        Button(action:action) {
            HStack(spacing:14) {
                Image(systemName:symbol).font(.title3).foregroundStyle(Color.lavender).frame(width:28)
                VStack(alignment:.leading,spacing:4) {
                    Text(label).font(.headline)
                    Text(detail).font(.caption).foregroundStyle(Color.mist)
                }
                Spacer()
                Image(systemName:"chevron.right").font(.caption).foregroundStyle(Color.mist)
            }.padding(.vertical,14).contentShape(Rectangle())
        }.buttonStyle(.plain)
    }
}
