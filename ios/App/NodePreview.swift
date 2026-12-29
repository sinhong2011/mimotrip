import SwiftUI

/// Only show the fields intended for review. Never interpolate a share URL,
/// passwords, identity keys or a subscription's token into the view tree.
struct NodeSummary: View {
    let node: ProxyNode
    var body: some View {
        VStack(alignment: .leading, spacing: 13) {
            HStack(spacing: 12) {
                Image(systemName: "globe.asia.australia.fill")
                    .font(.title2).foregroundStyle(Color.jade)
                    .frame(width: 44, height: 44).background(Color.jade.opacity(0.12), in: Circle())
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    Text(verbatim: node.name).font(.headline).lineLimit(3)
                    Text(node.kind.uppercased()).font(.caption.bold()).foregroundStyle(Color.lavender)
                }
                Spacer(minLength: 0)
            }
            Divider()
            field(MLS("伺服器"), node.host)
            field(MLS("連接埠"), String(node.port))
            field(MLS("傳輸"), node.transport.isEmpty ? MLS("預設") : node.transport.uppercased())
            field(MLS("安全層"), node.security.isEmpty || node.security == "none" ? MLS("未指定") : node.security.uppercased())
        }.privacySensitive().accessibilityElement(children: .contain)
    }
    private func field(_ label: String, _ value: String) -> some View {
        LabeledContent {
            Text(verbatim: value).foregroundStyle(.white)
                .multilineTextAlignment(.trailing).monospacedDigit()
        } label: {
            Text(label).foregroundStyle(Color.mist)
        }.font(.subheadline).accessibilityElement(children: .combine)
    }
}

struct NodeDetails: View {
    let target: NodeEditTarget
    let testing: Bool
    private var node: ProxyNode { target.node }
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject private var app: Client
    @State private var supported: [String]?
    @State private var compatible: ProxyNode?
    @State private var confirming = false
    @State private var error: String?
    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 16) {
                    NodeSummary(node: node).panel()
                    VStack(alignment: .leading, spacing: 8) {
                        ShareLink(item: node.maskedSummary, preview: SharePreview("MimoTrip")) {
                            Label("分享已隱藏位址的節點資料", systemImage: "square.and.arrow.up")
                                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        }.accessibilityIdentifier("node.shareInfo")
                        Divider()
                        NodeQRButton(node: node, labeled: true)
                    }.panel(16)
                    VStack(alignment: .leading, spacing: 10) {
                        Label("全域模式可用核心", systemImage: "cpu").font(.headline)
                        if let supported {
                            if supported.isEmpty { Text("沒有相容的核心。").foregroundStyle(.orange) }
                            ForEach(supported, id: \.self) { name in
                                Label(name, systemImage: "checkmark.circle.fill").foregroundStyle(Color.jade)
                            }
                        } else { ProgressView() }
                        Text("僅檢查本機能否產生設定，沒有連線或測速。")
                            .font(.footnote).foregroundStyle(Color.mist)
                    }.panel()
                    if let compatible {
                        VStack(alignment: .leading, spacing: 12) {
                            Label("跨核心相容副本", systemImage: "doc.on.doc").font(.headline)
                            Text("這個節點指定了 Xray 的 spiderX 路徑。sing-box 和 mihomo 沒有對應選項。建立副本會把該路徑設為預設值，原節點與金鑰不變。")
                                .font(.footnote).foregroundStyle(Color.mist)
                            if app.library.url != nil {
                                Text("訂閱清單由來源管理，無法在此追加。").font(.footnote)
                            } else if app.library.nodes.contains(where: { $0.link == compatible.link }) {
                                Text("清單中已有相容副本。").font(.footnote).foregroundStyle(Color.jade)
                            } else {
                                Button("建立相容副本") { confirming = true }.buttonStyle(.bordered)
                                    .disabled(app.busy || app.library.nodes.count >= 512)
                            }
                            if let error { Text(error).foregroundStyle(.orange).font(.footnote) }
                        }.panel()
                    }
                }.padding(18)
            }.background(Color.night).navigationTitle("節點詳情").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    NavigationLink("編輯節點") {
                        NodeEditor(target: target) { dismiss() }
                    }.disabled(!app.canEdit(node) || testing)
                }
                ToolbarItem(placement: .confirmationAction) { Button("完成") { dismiss() } }
            }
        }
        .confirmationDialog("新增相容副本並保留原節點？", isPresented: $confirming, titleVisibility: .visible) {
            Button("新增到清單") {
                guard let compatible, !app.busy, app.library.nodes.contains(node),
                      let draft = try? ImportDraft(prior: app.library, incoming: [compatible], source: nil, details: nil),
                      draft.canAppend, app.commitImport(draft, action: .addOnly) else {
                    error = MLS("清單已變更，無法新增副本。")
                    return
                }
                dismiss()
            }
        }
        .task(id: node.id) {
            let node = target.node
            let link = node.link
            let result = await Task.detached(priority: .userInitiated) {
                let titles = Choice.allCases.filter { choice in
                    choice != .auto && (try? EngineBridge.plan(choice, mode: "proxy", input: link, rules: "").0) == choice
                }.map(\.title)
                let copy = try? ProfileParser.portableReality(node)
                let canPlan = copy.map { portable in
                    [Choice.sing, .mihomo].allSatisfy {
                        (try? EngineBridge.plan($0, mode: "proxy", input: portable.link, rules: "").0) == $0
                    }
                } ?? false
                return (titles, canPlan ? copy : nil)
            }.value
            if !Task.isCancelled { supported = result.0; compatible = result.1 }
        }
    }
}

struct ImportPreview: View {
    let draft: ImportDraft
    @State private var search = ""
    @State private var expanded: UUID?
    private var visible: [ProxyNode] {
        search.isEmpty ? draft.nodes : draft.nodes.filter { node in
            [node.name, node.host, node.kind].contains { $0.localizedCaseInsensitiveContains(search) }
        }
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label("匯入預覽", systemImage: "doc.text.magnifyingglass").font(.headline)
                Spacer()
                Text(MLS("%d 個節點", draft.nodes.count)).font(.subheadline.weight(.medium)).foregroundStyle(Color.jade)
            }
            if let url = draft.url, let host = URL(string: url)?.host {
                Label(host, systemImage: "globe").privacySensitive().font(.footnote).foregroundStyle(Color.mist)
            }
            if draft.nodes.count == 1, let node = draft.nodes.first {
                NodeSummary(node: node)
            } else {
                if draft.nodes.count > 5 {
                    TextField("搜尋名稱、主機或協議", text: $search).textInputAutocapitalization(.never)
                        .autocorrectionDisabled().padding(12).background(Color.night, in: RoundedRectangle(cornerRadius: 12))
                }
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 4) {
                        ForEach(visible) { node in
                            DisclosureGroup(isExpanded: Binding(get: { expanded == node.id },
                                set: { expanded = $0 ? node.id : nil })) {
                                NodeSummary(node: node).padding(.vertical, 10)
                            } label: {
                                HStack {
                                    Text(verbatim: node.name).lineLimit(1).privacySensitive()
                                    Spacer()
                                    Text(node.kind.uppercased()).font(.caption.bold()).foregroundStyle(Color.lavender)
                                }.frame(minHeight: 44)
                            }
                            Divider()
                        }
                        if visible.isEmpty { Text("找不到相符節點").foregroundStyle(Color.mist) }
                    }
                }.frame(height: CGFloat(min(draft.nodes.count, 5)) * 56 + (expanded == nil ? 0 : 220))
            }
            if draft.duplicates > 0 { Text(MLS("已合併 %d 筆重複資料。", draft.duplicates)).font(.footnote) }
            if draft.url == nil && draft.added == 0 {
                Label("所有節點已在目前清單中。", systemImage: "checkmark.circle").foregroundStyle(Color.jade).font(.footnote)
            }
            Label("已隱藏連線憑證，確認前不會修改清單。", systemImage: "lock.shield")
                .font(.footnote).foregroundStyle(Color.mist)
        }.panel()
    }
}
