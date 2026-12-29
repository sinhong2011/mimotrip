import Foundation
import Network
import SwiftUI

@MainActor
private final class LatencyBatch: ObservableObject {
    @Published var times:[UUID:Int] = [:]
    @Published var running = false
    @Published var done = 0
    private(set) var total = 0
    private var waiting:[ProxyNode] = []
    private var active:[UUID:NWConnection] = [:]
    private var timers:[UUID:Task<Void,Never>] = [:]

    func run(_ nodes:[ProxyNode]) {
        stop()
        waiting = nodes.reversed()
        total = nodes.count
        done = 0
        for node in nodes {times[node.id] = nil}
        running = true
        advance()
    }
    func stop() {
        waiting = []
        for timer in timers.values { timer.cancel() }
        for socket in active.values { socket.stateUpdateHandler = nil; socket.cancel() }
        timers = [:]; active = [:]
        running = false
    }
    private func advance() {
        while active.count < 4, let node = waiting.popLast() {
            let id = node.id
            guard let port = UInt16(exactly:node.port).flatMap({NWEndpoint.Port(rawValue:$0)}) else {
                times[id] = -1; done += 1; continue
            }
            let socket = NWConnection(host:.init(node.host),port:port,using:.tcp)
            let start = DispatchTime.now().uptimeNanoseconds
            active[id] = socket
            socket.stateUpdateHandler = { [weak self, weak socket] state in
                let ms: Int
                switch state {
                case .ready: ms = max(1,Int((DispatchTime.now().uptimeNanoseconds - start)/1_000_000))
                case .failed,.cancelled: ms = -1
                default: return
                }
                Task { @MainActor in
                    if let socket { self?.finish(socket,id,ms) }
                }
            }
            socket.start(queue:.global(qos:.utility))
            timers[id] = Task { [weak self, weak socket] in
                do { try await Task.sleep(for:.seconds(4)) } catch {return}
                if let socket { self?.finish(socket,id,-1) }
            }
        }
        if active.isEmpty && waiting.isEmpty {running = false}
    }
    private func finish(_ socket:NWConnection,_ id:UUID,_ ms:Int) {
        guard active[id] === socket else {return}
        socket.stateUpdateHandler = nil
        socket.cancel()
        timers.removeValue(forKey:id)?.cancel()
        active[id] = nil
        times[id] = ms
        done += 1
        advance()
    }
}

struct NodeBrowser<Header: View>: View {
    @Environment(\.horizontalSizeClass) private var sizeClass
    let header: Header
    enum Filter:String, CaseIterable { case all="全部", favorite="收藏", recent="最近使用" }
    enum Order:String, CaseIterable { case original="原始順序", latency="延遲", name="名稱" }
    @EnvironmentObject private var app: Client
    @Environment(\.scenePhase) private var phase
    @StateObject private var batch = LatencyBatch()
    @State private var filter = Filter.all
    @State private var sort = Order.original
    @State private var kind = ""
    @State private var query = ""
    @State private var confirm = false
    @State private var groupEditor = false
    @State private var details: NodeEditTarget?
    @State private var editing: NodeEditTarget?
    @State private var removing:ProxyNode?
    @State private var update:SubscriptionChange?
    let selected: () -> Void
    private var kinds:[String] { Set(app.library.nodes.map(\.kind)).sorted() }
    private var matches:[ProxyNode] {
        let recents = app.library.recent ?? []
        let stars = app.library.favorites ?? []
        let group = app.library.activeGroup
        let nodes = app.library.nodes.filter { n in
            (group?.matches(n) ?? true) && (kind.isEmpty || n.kind == kind) &&
            (filter != .favorite || stars.contains(n.id)) && (filter != .recent || recents.contains(n.id)) &&
            (query.isEmpty || [n.name,n.host,n.kind,n.transport,n.security].contains { $0.localizedCaseInsensitiveContains(query) })
        }
        switch sort {
        case .name: return nodes.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        case .latency: return nodes.sorted { latency($0) < latency($1) }
        case .original:
            if filter == .recent {
                return nodes.sorted { (recents.firstIndex(of:$0.id) ?? 12) < (recents.firstIndex(of:$1.id) ?? 12) }
            }
            return nodes
        }
    }
    private func latency(_ node:ProxyNode) -> Int {
        guard let ms = batch.times[node.id] else {return Int.max-1}
        return ms < 0 ? Int.max : ms
    }
    private func choose(_ node:ProxyNode) {
        guard !app.locked else {return}
        batch.stop()
        app.select(node)
        selected()
    }
    private func subscription(_ url: String, number: Int, info: SubscriptionInfo?) -> some View {
        return VStack(alignment:.leading,spacing:10) {
            HStack {
                VStack(alignment: .leading, spacing: 4) {
                    Label(MLS("訂閱 %d", number), systemImage:"rectangle.stack").font(.headline)
                    Text(verbatim: URL(string: url)?.host ?? MLS("HTTPS 訂閱"))
                        .font(.footnote).lineLimit(2).foregroundStyle(Color.mist).privacySensitive()
                }
                Spacer()
                SubscriptionQRButton(url:url)
                Button { Task { update = await app.previewRefresh(url) } } label: {
                    if app.busy {ProgressView().frame(width:44,height:44)}
                    else {Image(systemName:"arrow.triangle.2.circlepath").frame(width:44,height:44)}
                }.disabled(app.busy || batch.running).accessibilityLabel("更新訂閱")
            }
            if let info {
                if let total = info.total,let left = info.remaining {
                    let format = ByteCountFormatter()
                    Text(MLS("剩餘 %@ / %@", format.string(fromByteCount: Int64(clamping: left)), format.string(fromByteCount: Int64(clamping: total))))
                        .font(.subheadline.weight(.semibold))
                    ProgressView(value:1-Double(left)/Double(total)).tint(.jade)
                }
                if let until = info.expires {
                    Text(MLS("到期日 %@", until.formatted(date: .abbreviated, time: .omitted)))
                        .font(.caption).foregroundStyle(until < .now ? Color.orange : .mist)
                }
                Text(MLS("最近更新 %@", info.fetched.formatted(date: .abbreviated, time: .shortened)) +
                     (info.hours.map { " · " + MLS("建議每 %d 小時更新", $0) } ?? ""))
                    .font(.caption).foregroundStyle(Color.mist)
            }
        }.panel(16)
    }
    var body: some View {
        let list = matches
        let candidates = list.filter(\.supportsTCPProbe)
        let best = candidates.filter { (batch.times[$0.id] ?? -1)>0 }.min { latency($0) < latency($1) }
        let inset: CGFloat = sizeClass == .regular ? 24 : 18
        List {
            Group {
                header.padding(.top, 7).padding(.bottom, 6).buttonStyle(.borderless)
                if let url = app.library.url {
                    subscription(url, number: 1, info: app.library.subscriptionInfo).buttonStyle(.borderless)
                }
                let feeds = app.library.additionalFeeds ?? []
                ForEach(feeds.indices, id: \.self) { index in
                    subscription(feeds[index].url, number: index + 2, info: feeds[index].info).buttonStyle(.borderless)
                }
                VStack(spacing:14) {
                    HStack(spacing:12) {
                        Image(systemName:"magnifyingglass").foregroundStyle(Color.mist)
                        TextField("搜尋節點、協定或傳輸方式",text:$query)
                            .autocorrectionDisabled().textInputAutocapitalization(.never)
                        if !query.isEmpty {Button {query=""} label:{Image(systemName:"xmark.circle.fill")}.accessibilityLabel("清除搜尋")}
                    }.padding(12).background(Color.night,in:RoundedRectangle(cornerRadius:14))
                    groupFilter
                    Picker("節點篩選",selection:$filter) {
                        ForEach(Filter.allCases,id:\.self){Text(MLS($0.rawValue)).tag($0)}
                    }.pickerStyle(.segmented)
                    HStack {
                        Menu {
                            Picker("協定",selection:$kind) {
                                Text("所有協定").tag("")
                                ForEach(kinds,id:\.self) {Text($0.uppercased()).tag($0)}
                            }
                            Picker("排序",selection:$sort) {
                                ForEach(Order.allCases,id:\.self) {Text(MLS($0.rawValue)).tag($0)}
                            }
                        } label:{
                            Label(kind.isEmpty ? MLS("%d 個節點", list.count) : "\(kind.uppercased()) · \(list.count)",systemImage:"line.3.horizontal.decrease.circle")
                        }.accessibilityLabel("協定和排序")
                        Spacer()
                        if batch.running {
                            Button(MLS("停止 %d/%d", batch.done, batch.total)) {batch.stop()}
                        } else {
                            Button {confirm = true} label:{Label("批次測試",systemImage:"waveform.path.ecg")}
                                .disabled(app.locked || candidates.isEmpty)
                        }
                    }.font(.subheadline.weight(.medium))
                    if candidates.count < list.count {
                        Text(MLS("略過 %d 個不適用 TCP 握手的節點。請連線後使用出口診斷。", list.count - candidates.count))
                            .font(.footnote).foregroundStyle(Color.mist)
                    }
                    if batch.running {
                        ProgressView(value:Double(batch.done),total:Double(max(1,batch.total))).tint(.jade)
                    } else if let best, !app.locked {
                        Button { choose(best) } label: {
                            HStack {
                                Image(systemName:"bolt.fill")
                                Text("選用最低延遲").font(.footnote.bold())
                                Spacer()
                                Text(best.name).lineLimit(1).privacySensitive()
                                Text("\(latency(best)) ms").monospacedDigit()
                            }.font(.caption).foregroundStyle(Color.jade)
                        }
                    }
                }.panel(16).buttonStyle(.borderless)
                if app.active {
                    Label("點按節點查看或分享。切換節點或修改目前節點前，請先中斷連線。", systemImage: "info.circle")
                        .font(.footnote).foregroundStyle(Color.mist)
                }
                if list.isEmpty {
                    ContentUnavailableView("沒有符合的節點",systemImage:"line.3.horizontal.decrease.circle",
                        description:Text("試試其他篩選條件，或點選星號加入收藏。"))
                }
                ForEach(list) { node in row(node) }
            }
            .listRowInsets(EdgeInsets(top:5, leading:inset, bottom:5, trailing:inset))
            .listRowSeparator(.hidden)
            .listRowBackground(Color.clear)
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .sheet(item:$update) { change in
            SubscriptionReview(change:change)
                .presentationBackground(Color.night)
                .presentationDetents([.medium,.large])
        }
        .confirmationDialog(MLS("測試 %d 個節點的 TCP 延遲？", candidates.count),isPresented:$confirm,titleVisibility:.visible) {
            Button("開始測試"){ batch.run(candidates) }
        } message:{ Text("會直接連線至清單中的伺服器，每次最多 4 個。僅測量 TCP 握手，不代表代理可用性或 UDP 速度。") }
        .alert("移除此節點？",isPresented:Binding(get:{ removing != nil },set:{ if !$0 { removing=nil }}),presenting:removing) {node in
            Button("移除",role:.destructive){app.removeNode(node)}
            Button("取消",role:.cancel){}
        } message:{_ in
            Text(app.library.url == nil ? MLS("這只會修改目前清單。要保留變更，請另外儲存到鑰匙圈。") :
                 MLS("只移除此本機編輯。更新訂閱時，來源提供的節點會重新出現。要保留變更，請另外儲存到鑰匙圈。"))
        }
        .sheet(isPresented: $groupEditor) {
            GroupEditor(groups: app.library.smartGroups ?? [], nodes: app.library.nodes,
                        selectedID: app.library.selectedGroup) { groups, active in
                guard (try? SmartGroup.validate(groups)) != nil else { return }
                app.library.smartGroups = groups
                chooseGroup(active)
            }.presentationBackground(Color.night)
        }
        .sheet(item: $details) { target in
            NodeDetails(target: target, testing: batch.running).presentationBackground(Color.night)
        }
        .sheet(item: $editing) { target in
            NavigationStack {
                NodeEditor(target: target) { editing = nil }
            }.presentationBackground(Color.night)
        }
        .onDisappear {batch.stop(); batch.times = [:]}
        .onChange(of:phase){_,phase in if phase != .active {batch.stop(); batch.times = [:]}}
        .onChange(of:app.locked){_,locked in if locked {batch.stop(); batch.times = [:]}}
        .onChange(of:app.library.nodes){_,_ in batch.stop();batch.times = [:];kind=""}
    }
    private func chooseGroup(_ id: UUID?) {
        batch.stop()
        batch.times = [:]
        query = ""
        kind = ""
        filter = .all
        app.library.selectedGroup = id
        app.dirty = true
    }

    private var groupFilter: some View {
        HStack(spacing: 12) {
            Menu {
                Button { chooseGroup(nil) } label: {
                    Label("所有群組", systemImage: app.library.activeGroup == nil ? "checkmark" : "square.stack")
                }
                ForEach(app.library.smartGroups ?? []) { group in
                    Button { chooseGroup(group.id) } label: {
                        Label(group.name, systemImage: group.id == app.library.selectedGroup ? "checkmark" : "folder")
                    }
                }
                Divider()
                Button { groupEditor = true } label: { Label("管理智慧群組", systemImage: "slider.horizontal.3") }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "rectangle.stack.fill")
                    Text(verbatim: app.library.activeGroup?.name ?? MLS("所有群組")).lineLimit(1).privacySensitive()
                    Image(systemName: "chevron.down").font(.caption.bold())
                }.frame(minHeight: 42)
            }.accessibilityLabel("選擇智慧群組")
            Spacer()
            Button { groupEditor = true } label: {
                Label("智慧群組", systemImage: "folder.badge.plus").frame(minHeight: 42)
            }.accessibilityLabel("管理智慧群組")
        }.font(.subheadline.weight(.medium)).disabled(batch.running || app.busy)
    }

    private func row(_ node:ProxyNode)->some View {
        let star = app.library.favorites?.contains(node.id) == true
        let chosen = node.id == app.library.current?.id
        let local = app.library.localEdits?.contains(node.id) == true
        return HStack(spacing:4) {
            Button {
                if app.locked { details = NodeEditTarget(node: node, source: app.library.url) }
                else { choose(node) }
            } label:{
                HStack(spacing:10) {
                    Image(systemName:chosen ? "checkmark.circle.fill" : "circle")
                        .foregroundStyle(chosen ? Color.jade : .mist)
                    VStack(alignment:.leading,spacing:5) {
                        Text(node.name).font(.headline).lineLimit(1).privacySensitive()
                        Text(node.maskedSummary).font(.caption).foregroundStyle(Color.mist).lineLimit(2)
                        if local {
                            Label("本機編輯", systemImage: "pencil").font(.caption).foregroundStyle(Color.lavender)
                        }
                        if let ms = batch.times[node.id] {
                            Text(ms < 0 ? MLS("TCP 無回應") : "TCP · \(ms) ms")
                                .font(.caption.weight(.semibold)).foregroundStyle(ms < 0 ? Color.orange : .jade)
                        }
                    }
                    Spacer(minLength:0)
                }.contentShape(Rectangle())
            }.buttonStyle(.plain)
            Button {app.library.star(node.id); app.dirty = true} label:{
                Image(systemName:star ? "star.fill" : "star").foregroundStyle(star ? Color.yellow : .mist)
                    .frame(width:44,height:44)
            }.accessibilityLabel(star ? MLS("取消收藏") : MLS("加入收藏"))
            Button { details = NodeEditTarget(node: node, source: app.library.url) } label: {
                Image(systemName:"info.circle").frame(width:44,height:44)
            }.accessibilityLabel("節點詳情").accessibilityHint(Text(verbatim: node.name))
            NodeQRButton(node:node)
        }.panel(12).buttonStyle(.borderless)
        .swipeActions(edge:.leading, allowsFullSwipe:true) {
            Button { app.library.star(node.id); app.dirty = true } label: {
                Label(star ? MLS("取消收藏") : MLS("加入收藏"), systemImage:star ? "star.slash" : "star.fill")
            }.tint(.orange)
        }
        .swipeActions(edge:.trailing, allowsFullSwipe:false) {
            if app.canEdit(node) && !batch.running {
                if app.library.url == nil || local {
                    Button { removing = node } label: {
                        Label("移除節點", systemImage:"trash")
                    }.tint(.red)
                }
                Button { editing = NodeEditTarget(node:node, source:app.library.url) } label: {
                    Label("編輯節點", systemImage:"pencil")
                }.tint(Color.indigo)
            }
        }
        .contextMenu {
            Button { details = NodeEditTarget(node: node, source: app.library.url) } label: {
                Label("節點詳情", systemImage: "info.circle")
            }
            Button { editing = NodeEditTarget(node: node, source: app.library.url) } label: {
                Label("編輯節點", systemImage: "pencil")
            }.disabled(!app.canEdit(node) || batch.running)
            if app.library.url == nil || local {
                Button(role:.destructive) {removing = node} label:{Label("移除節點",systemImage:"trash")}
                    .disabled(!app.canEdit(node) || batch.running)
            }
        }
    }
}

private struct SubscriptionReview:View {
    let change:SubscriptionChange
    @EnvironmentObject private var app:Client
    @Environment(\.dismiss) private var dismiss
    private var affectsConnection: Bool {
        guard app.active else { return false }
        guard let current = app.library.current else { return !change.nodes.isEmpty }
        return !change.nodes.contains(current)
    }
    var body: some View {
        NavigationStack {
            List {
                Section {
                    HStack {
                        Label(MLS("新增 %d", change.added.count),systemImage:"plus.circle.fill").foregroundStyle(Color.jade)
                        Spacer()
                        Label(MLS("移除 %d", change.removed.count),systemImage:"minus.circle.fill").foregroundStyle(Color.orange)
                    }
                    if affectsConnection {
                        Label("中斷連線後才可取代目前設定。", systemImage: "lock").foregroundStyle(Color.orange)
                    }
                    if change.losesSelection, let first = change.nodes.first {
                        Text(MLS("目前選取的節點將移除。套用後會改選「%@」。", first.name)).foregroundStyle(.orange).privacySensitive()
                    }
                    if change.lostFavorites>0 { Text(MLS("將移除 %d 個收藏", change.lostFavorites)).foregroundStyle(.orange) }
                    if let count = app.library.localEdits?.count, count > 0 {
                        Text(MLS("已保留 %d 個本機編輯的節點。", count)).foregroundStyle(Color.jade)
                    }
                    Text(MLS("更新後共 %d 個節點。連線設定改變時會列為移除和新增。套用後仍需手動儲存到鑰匙圈。", change.nodes.count))
                        .font(.footnote).foregroundStyle(Color.mist)
                }.listRowBackground(Color.plate)
                if !change.removed.isEmpty {list(MLS("移除的節點"),change.removed)}
                if !change.added.isEmpty {list(MLS("新增的節點"),change.added)}
            }.scrollContentBackground(.hidden).background(Color.night)
            .navigationTitle("預覽訂閱更新").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement:.cancellationAction){ Button("取消"){dismiss()} }
                ToolbarItem(placement:.confirmationAction){
                    Button("套用更新"){ app.accept(change);dismiss() }.disabled(app.busy || affectsConnection)
                }
            }
        }.preferredColorScheme(.dark).tint(Color.lavender)
    }
    func list(_ title:String,_ nodes:[ProxyNode]) -> some View {
        Section(title) {
            ForEach(nodes) { node in
                VStack(alignment:.leading,spacing:4) {
                    Text(node.name).lineLimit(1).privacySensitive()
                    Text(node.maskedSummary).font(.caption).foregroundStyle(Color.mist)
                }
            }
        }.listRowBackground(Color.plate)
    }
}
