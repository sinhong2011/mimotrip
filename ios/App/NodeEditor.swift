import SwiftUI

/// Freeze both identities when the user opens the row. Recheck on commit,
/// including after a subscription refresh or a change of VPN state.
struct NodeEditTarget: Identifiable {
    let node: ProxyNode
    let source: String?
    var id: UUID { node.id }
}

struct NodeEditor: View {
    let target: NodeEditTarget
    let committed: () -> Void
    @EnvironmentObject private var app: Client
    @Environment(\.dismiss) private var dismiss
    @State private var replace = false
    @State private var name: String
    @State private var host: String
    @State private var port: String
    @State private var serverName = ""
    @State private var originalSNI: String?
    @State private var credential = ""
    @State private var link = ""
    @State private var preview: ProxyNode?
    @State private var previewSNI: String?
    @State private var error: String?
    @State private var loaded = false

    init(target: NodeEditTarget, committed: @escaping () -> Void) {
        self.target = target
        self.committed = committed
        _name = State(initialValue: target.node.name)
        _host = State(initialValue: target.node.host)
        _port = State(initialValue: String(target.node.port))
    }

    private var changed: Bool {
        if replace { return !link.isEmpty }
        return name != target.node.name || host != target.node.host ||
            port != String(target.node.port) || serverName != (originalSNI ?? "") || !credential.isEmpty
    }

    var body: some View {
        Form {
            if let preview {
                review(preview)
            } else {
                Section {
                    Picker("編輯方式", selection: $replace) {
                        Text("修改欄位").tag(false)
                        Text("換用分享連結").tag(true)
                    }.pickerStyle(.segmented)
                }.listRowBackground(Color.plate)
                if replace { replacement } else { fields }
            }
            if target.source != nil {
                Section {
                    Label("保留本機編輯", systemImage: "pin.fill").foregroundStyle(Color.jade)
                    Text("更新這份訂閱時會保留你的修改。若連線設定不同，來源的原節點也會再出現。換用其他訂閱或取代清單會移除本機編輯。")
                        .font(.footnote).foregroundStyle(Color.mist)
                }.listRowBackground(Color.plate)
            }
            if !app.canEdit(target.node) {
                Text("請先中斷 VPN，並等待目前的操作完成。").foregroundStyle(.orange).listRowBackground(Color.plate)
            }
        }
        .scrollContentBackground(.hidden).background(Color.night)
        .navigationTitle(preview == nil ? MLS("編輯節點") : MLS("確認節點"))
        .navigationBarTitleDisplayMode(.inline).navigationBarBackButtonHidden()
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button(preview == nil ? MLS("取消") : MLS("返回")) {
                    if preview == nil { dismiss() } else { preview = nil }
                }
            }
            ToolbarItem(placement: .confirmationAction) {
                Button(preview == nil ? MLS("預覽") : MLS("套用變更"), action: advance)
                    .disabled(!loaded || !changed || !app.canEdit(target.node))
            }
        }
        .interactiveDismissDisabled(changed)
        .onAppear {
            guard !loaded else { return }
            do {
                originalSNI = try ProfileParser.serverName(target.node)
                serverName = originalSNI ?? ""
            } catch {
                replace = true
                self.error = MLS("無法讀取原節點，請改用新的分享連結。")
            }
            loaded = true
        }
        .alert("無法編輯節點", isPresented: Binding(get: { error != nil }, set: { if !$0 { error = nil } })) {
            Button("知道了", role: .cancel) {}
        } message: { Text(error ?? "") }
        .preferredColorScheme(.dark).tint(Color.lavender)
    }

    @ViewBuilder private var fields: some View {
        Section {
            LabeledContent("名稱") {
                TextField("節點名稱", text: $name).accessibilityIdentifier("node.name")
            }
            LabeledContent("伺服器") {
                TextField("主機名稱或 IP", text: $host)
                    .keyboardType(.asciiCapable).accessibilityIdentifier("node.host")
            }
            LabeledContent("連接埠") {
                TextField("1–65535", text: $port)
                    .keyboardType(.numberPad).monospacedDigit().accessibilityIdentifier("node.port")
            }
            if originalSNI != nil {
                LabeledContent("SNI") {
                    TextField("伺服器名稱", text: $serverName)
                        .keyboardType(.asciiCapable).accessibilityIdentifier("node.sni")
                }
            }
        } header: {
            Text(target.node.maskedSummary)
        } footer: {
            Text("變更協定、傳輸方式或其他進階參數時，請換用新的分享連結。")
        }
        .multilineTextAlignment(.trailing).privacySensitive().textInputAutocapitalization(.never)
        .autocorrectionDisabled().listRowBackground(Color.plate)
        Section {
            SecureField("留空保留原值", text: $credential)
                .privacySensitive().autocorrectionDisabled().textInputAutocapitalization(.never)
                .accessibilityIdentifier("node.credential")
        } header: {
            Text(["vless", "vmess"].contains(target.node.kind) ? MLS("新的使用者 ID") : MLS("新的密碼"))
        } footer: {
            Text("只在需要更換時輸入。原有認證資料不會顯示。")
        }.listRowBackground(Color.plate)
    }

    private var replacement: some View {
        Section {
            SecureField("一條節點分享連結", text: $link)
                .privacySensitive().autocorrectionDisabled().textInputAutocapitalization(.never)
                .accessibilityIdentifier("node.link")
            PasteButton(payloadType: String.self) { values in
                guard values.count == 1, let value = values.first else {
                    error = MLS("一次請貼上一條分享連結。")
                    return
                }
                link = value
            }
        } header: { Text("新的分享連結") }
        footer: { Text("將以新連結完整取代此節點的名稱、連線設定和認證資料。預覽時不會連線。") }
        .listRowBackground(Color.plate)
    }

    @ViewBuilder private func review(_ updated: ProxyNode) -> some View {
        Section {
            NodeSummary(node: updated)
            if let previewSNI {
                LabeledContent("SNI", value: previewSNI.isEmpty ? MLS("預設") : previewSNI).privacySensitive()
            }
            Label(replace || !credential.isEmpty ? MLS("更新認證資料") : MLS("沿用原有認證資料"), systemImage: "lock.fill")
                .font(.subheadline).foregroundStyle(Color.lavender)
            if updated.host != target.node.host || updated.port != target.node.port {
                Text("伺服器或連接埠已變更。請確認你信任新的連線目的地。").font(.footnote).foregroundStyle(.orange)
            }
        } header: { Text("套用後") }
        footer: {
            Text("保留目前的選取、收藏與最近使用記錄。若要在下次開啟時保留修改，請另按「儲存到本機鑰匙圈」。")
        }.listRowBackground(Color.plate)
    }

    private func advance() {
        guard loaded, app.canEdit(target.node), changed else { return }
        do {
            if let preview {
                try app.editNode(target.node, source: target.source, to: preview)
                credential = ""
                link = ""
                committed()
                return
            }
            let next = try replace ? ProfileParser.replacement(link) :
                ProfileParser.edit(target.node, name: name, host: host, port: port,
                                   serverName: serverName == (originalSNI ?? "") ? nil : serverName,
                                   credential: credential)
            previewSNI = try ProfileParser.serverName(next)
            preview = next
        } catch let failure as EngineBridge.Failure {
            error = failure.reason
        } catch {
            self.error = MLS("請確認節點格式後再試。")
        }
    }
}
