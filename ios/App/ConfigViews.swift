import SwiftUI
import UniformTypeIdentifiers

struct ConfigProgress: View {
    let batch: ConfigFrames
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label(MLS("已收到 %d / %d 頁", batch.frames.count, batch.count), systemImage: "qrcode.viewfinder")
                .font(.headline.monospacedDigit()).foregroundStyle(Color.jade)
            ProgressView(value: Double(batch.frames.count), total: Double(batch.count)).tint(.jade)
            if !batch.complete {
                Text("請繼續掃描或貼上同一組設定碼，順序不限。").font(.footnote)
            }
        }
    }
}

private struct TransferPassword: View {
    @Binding var value: String
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            SecureField("分享密碼", text: $value)
                .textInputAutocapitalization(.never).autocorrectionDisabled()
                .textContentType(.none).submitLabel(.done)
                .privacySensitive().accessibilityIdentifier("config.password")
                .padding(14).background(Color.night, in: RoundedRectangle(cornerRadius: 14))
            Text("請輸入至少 10 個字元且不超過 128 位元組的密碼。").font(.footnote).foregroundStyle(Color.mist)
        }
    }

    static func valid(_ value: String) -> Bool {
        value.unicodeScalars.count >= 10 && value.utf8.count <= 128 && value.contains { !$0.isWhitespace }
    }
}

/// Hand only ciphertext to the system share sheet. No persistent copy in the app's Documents folder.
private struct EncryptedConfigFile: Transferable {
    let frames: [String]
    static var transferRepresentation: some TransferRepresentation {
        DataRepresentation(exportedContentType: UTType(exportedAs: "com.mimotrip.encrypted-config", conformingTo: .plainText)) {
            (file: Self) in Data(file.frames.joined(separator: "\n").utf8)
        }
        .suggestedFileName("MimoTrip.mimoconfig")
    }
}

struct ConfigExport: View {
    var node: ProxyNode? = nil
    @EnvironmentObject private var app: Client
    @Environment(\.scenePhase) private var phase
    @State private var transfer: ConfigTransfer?
    @State private var passphrase = ""
    @State private var busy = false
    @State private var error: String?
    @State private var frames: [String] = []

    var body: some View {
        Group {
            if !frames.isEmpty {
                ConfigCodes(frames: frames) { frames = [] }
            } else if let transfer {
                ConfigChoices(transfer: transfer, passphrase: $passphrase, busy: busy, error: error) { choices in
                    let value = passphrase
                    passphrase = ""
                    busy = true
                    error = nil
                    Task {
                        defer { busy = false }
                        do {
                            let output = try await Task.detached(priority: .userInitiated) {
                                try transfer.seal(choices, password: value)
                            }.value
                            if phase == .active { frames = output }
                        } catch {
                            self.error = (error as? EngineBridge.Failure)?.reason ?? MLS("未能加密設定。")
                        }
                    }
                }
            } else {
                ProgressView()
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity).background(Color.night)
        .navigationTitle("加密分享設定").navigationBarTitleDisplayMode(.inline)
        .task {
            if let node {
                transfer = ConfigTransfer(node: node)
                return
            }
            let snapshot = app.library
            transfer = await Task.detached(priority: .userInitiated) { ConfigTransfer(library: snapshot) }.value
        }
        .onChange(of: phase) { _, new in
            if new != .active { passphrase = ""; frames = [] }
        }
        .privacySensitive()
    }
}

private struct ConfigCodes: View {
    let frames: [String]
    let hide: () -> Void
    @Environment(\.scenePhase) private var phase
    @State private var page = 0
    @State private var copied = false
    @State private var image: CGImage?

    var body: some View {
        ScrollView {
            VStack(spacing: 18) {
                Label(MLS("第 %d / %d 頁", page + 1, frames.count), systemImage: "lock.fill")
                    .font(.headline.monospacedDigit()).foregroundStyle(Color.jade)
                if let image, phase == .active {
                    Image(decorative: image, scale: 1).interpolation(.none).resizable().scaledToFit()
                        .frame(maxWidth: 380).padding(24).background(.white, in: RoundedRectangle(cornerRadius: 22))
                        .accessibilityHidden(true)
                } else {
                    ProgressView().frame(height: 240)
                }
                if frames.count > 1 {
                    HStack {
                        Button { image = nil; page -= 1 } label: { Label("上一頁", systemImage: "chevron.left") }
                            .disabled(page == 0)
                        Spacer()
                        Button { image = nil; page += 1 } label: { Label("下一頁", systemImage: "chevron.right") }
                            .disabled(page + 1 >= frames.count)
                    }.buttonStyle(.bordered).controlSize(.large)
                }
                Text("在另一台裝置上使用 MimoTrip 逐頁掃描。請另行告知密碼。")
                    .font(.callout).foregroundStyle(Color.mist).multilineTextAlignment(.center)
                ShareLink(item: EncryptedConfigFile(frames: frames),
                          preview: SharePreview("MimoTrip.mimoconfig", image: Image(systemName: "lock.doc"))) {
                    Label("分享加密檔案", systemImage: "square.and.arrow.up").spotlight()
                }.accessibilityIdentifier("config.shareFile")
                Button {
                    UIPasteboard.general.setItems([[UTType.plainText.identifier: frames.joined(separator: "\n")]],
                                                  options: [.expirationDate: Date().addingTimeInterval(120)])
                    copied = true
                } label: {
                    Label(copied ? MLS("已複製，兩分鐘後到期") : MLS("複製全部加密文字"),
                          systemImage: copied ? "checkmark" : "doc.on.doc")
                }.frame(minHeight: 44).accessibilityIdentifier("config.copy")
                Button(action: hide) {
                    Label("立即隱藏", systemImage: "eye.slash").spotlight()
                }.accessibilityIdentifier("config.hide")
            }.frame(maxWidth: 460).padding(20).frame(maxWidth: .infinity)
        }
        .task(id: page) {
            let frame = frames[page]
            let code = await Task.detached(priority: .userInitiated) { QRItem.image(Data(frame.utf8)) }.value
            guard !Task.isCancelled else { return }
            image = code
            do { try await Task.sleep(for: .seconds(120)) } catch { return }
            hide()
        }
    }
}

struct ConfigImport: View {
    let batch: ConfigFrames
    let cancel: () -> Void
    let imported: () -> Void
    @EnvironmentObject private var app: Client
    @Environment(\.scenePhase) private var phase
    @State private var passphrase = ""
    @State private var transfer: ConfigTransfer?
    @State private var duplicates = Set<ConfigItem>()
    @State private var reviewed: UInt64 = 0
    @State private var busy = false
    @State private var error: String?
    @State private var work: Task<Void, Never>?

    var body: some View {
        Group {
            if let transfer {
                ConfigChoices(transfer: transfer, duplicates: duplicates, keepPreferences: app.hasProfile,
                              protectingConnection: app.active, busy: busy || app.busy || app.saving, error: error) { choices in
                    commit(transfer, choices)
                }
            } else {
                ScrollView {
                    VStack(spacing: 18) {
                        Image(systemName: "lock.shield.fill").font(.system(size: 40)).foregroundStyle(Color.lavender)
                            .frame(width: 86, height: 86).background(Color.lavender.opacity(0.12), in: Circle())
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 16) {
                            ConfigProgress(batch: batch)
                            Text("解密後可逐項選擇。確認前不會修改清單。").font(.callout).foregroundStyle(Color.mist)
                            TransferPassword(value: $passphrase).disabled(busy)
                            if let error { Text(error).font(.footnote).foregroundStyle(.orange) }
                            Button(action: unlock) {
                                HStack {
                                    if busy { ProgressView().tint(.night) }
                                    Label("解密並預覽", systemImage: "lock.open").frame(maxWidth: .infinity)
                                }.spotlight()
                            }.disabled(busy || !TransferPassword.valid(passphrase))
                                .accessibilityIdentifier("config.open")
                        }.panel()
                        Button("重新開始", action: cancel).disabled(busy)
                    }.frame(maxWidth: 520).padding(18).frame(maxWidth: .infinity)
                }.scrollDismissesKeyboard(.interactively)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity).background(Color.night)
        .navigationTitle(transfer == nil ? MLS("加密設定") : MLS("預覽設定"))
        .onDisappear { work?.cancel(); passphrase = "" }
        .onChange(of: phase) { _, new in
            guard new == .background else { return }
            work?.cancel()
            transfer = nil
            passphrase = ""
            error = nil
            busy = false
        }
        .privacySensitive()
    }

    private func unlock() {
        let value = passphrase
        passphrase = ""
        error = nil
        busy = true
        let prior = app.library
        let revision = app.revision
        work = Task {
            defer { if !Task.isCancelled { busy = false } }
            do {
                let result = try await Task.detached(priority: .userInitiated) { [batch] in
                    let config = try batch.open(password: value)
                    return (config, config.duplicates(in: prior))
                }.value
                guard !Task.isCancelled else { return }
                reviewed = revision
                duplicates = result.1
                transfer = result.0
            } catch {
                if !Task.isCancelled { self.error = (error as? EngineBridge.Failure)?.reason ?? MLS("設定內容無效或不受支援。") }
            }
        }
    }

    private func commit(_ config: ConfigTransfer, _ choices: Set<ConfigItem>) {
        guard !busy, !app.busy, !app.saving else { return }
        busy = true
        error = nil
        let prior = app.library
        work = Task {
            defer { if !Task.isCancelled { busy = false } }
            do {
                let next = try await Task.detached(priority: .userInitiated) {
                    try config.merging(choices, into: prior)
                }.value
                guard !Task.isCancelled else { return }
                guard !app.active || next.preservesConnection(of: prior) else {
                    error = MLS("中斷連線後才可取代目前設定。")
                    return
                }
                guard app.commitConfig(next, reviewed: reviewed) else {
                    error = MLS("清單已變更。請重新預覽後再匯入。")
                    return
                }
                imported()
            } catch {
                guard !Task.isCancelled else { return }
                switch error {
                case InputError.duplicate: self.error = MLS("這些項目已在目前設定中。")
                case InputError.tooMany: self.error = MLS("合併後超過 512 個節點，請減少選取數量。")
                case InputError.oversized: self.error = MLS("合併後的規則超過 128 KiB。")
                default: self.error = (error as? EngineBridge.Failure)?.reason ?? MLS("設定內容無效或不受支援。")
                }
            }
        }
    }
}

private struct ConfigChoices: View {
    let transfer: ConfigTransfer
    let duplicates: Set<ConfigItem>
    let protectingConnection: Bool
    let passphrase: Binding<String>?
    let busy: Bool
    let error: String?
    let submit: (Set<ConfigItem>) -> Void
    @State private var choices: Set<ConfigItem>
    private var exporting: Bool { passphrase != nil }

    init(transfer: ConfigTransfer, duplicates: Set<ConfigItem> = [], keepPreferences: Bool = false,
         protectingConnection: Bool = false, passphrase: Binding<String>? = nil, busy: Bool, error: String?, submit: @escaping (Set<ConfigItem>) -> Void) {
        self.transfer = transfer
        self.duplicates = duplicates
        self.protectingConnection = protectingConnection
        self.passphrase = passphrase
        self.busy = busy
        self.error = error
        self.submit = submit
        var initial = transfer.all.subtracting(duplicates)
        if keepPreferences { initial.subtract(transfer.preferences) }
        if protectingConnection { initial = initial.filter(\.canAddWhileConnected) }
        _choices = State(initialValue: initial)
    }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 16) {
                VStack(alignment: .leading, spacing: 12) {
                    if let passphrase {
                        Label("選擇分享內容", systemImage: "lock.shield").font(.headline).foregroundStyle(Color.jade)
                        Text("節點含連線憑證。訂閱含完整網址，可下載其他節點。只與信任的人分享，請另行告知密碼。")
                        TransferPassword(value: passphrase)
                    } else {
                        Label("選擇匯入內容", systemImage: "checklist").font(.headline).foregroundStyle(Color.jade)
                        Text("保留現有項目並略過重複資料。只會套用勾選的設定，不會下載訂閱、連線或儲存到鑰匙圈。")
                        if protectingConnection {
                            Label("連線期間可加入節點和訂閱。分流及連線設定僅供預覽。", systemImage: "lock")
                                .foregroundStyle(Color.jade)
                        }
                    }
                }.font(.footnote).foregroundStyle(Color.mist).lineSpacing(3).panel()
                section(MLS("訂閱"), symbol: "rectangle.stack", items: transfer.subscriptions.indices.map(ConfigItem.subscription))
                section(MLS("節點"), symbol: "globe", items: transfer.nodes.indices.map(ConfigItem.node))
                section(MLS("分流規則"), symbol: "arrow.triangle.branch", items: transfer.routing.indices.map(ConfigItem.routing))
                section(MLS("連線設定"), symbol: "slider.horizontal.3", items: transfer.preferences)
            }.frame(maxWidth: 580).padding(18).frame(maxWidth: .infinity)
        }
        .scrollDismissesKeyboard(.interactively)
        .disabled(busy)
        .onChange(of: protectingConnection) { _, protect in
            if protect { choices = choices.filter(\.canAddWhileConnected) }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(spacing: 8) {
                if let error { Text(error).font(.footnote).foregroundStyle(.orange) }
                Button { submit(choices) } label: {
                    HStack {
                        if busy { ProgressView().tint(.night) }
                        Label(exporting ? MLS("產生加密 QR 碼 · %d", choices.count) : MLS("確認匯入 · %d", choices.count),
                              systemImage: exporting ? "qrcode" : "checkmark.circle.fill")
                            .frame(maxWidth: .infinity)
                    }.spotlight()
                }
                .disabled(busy || choices.isEmpty || (passphrase.map { !TransferPassword.valid($0.wrappedValue) } ?? false))
                .accessibilityIdentifier(exporting ? "config.seal" : "config.commit")
            }.frame(maxWidth: 560).padding(.horizontal, 18).padding(.vertical, 10).frame(maxWidth: .infinity)
                .background(.ultraThinMaterial)
        }
    }

    private func disabled(_ item: ConfigItem) -> Bool {
        if item == .selected, let index = transfer.selected, !choices.contains(.node(index)) { return true }
        return duplicates.contains(item) || (protectingConnection && !item.canAddWhileConnected)
    }

    private func change(_ items: [ConfigItem], add: Bool) {
        if add { choices.formUnion(items) } else { choices.subtract(items) }
        if let selected = transfer.selected, !choices.contains(.node(selected)) { choices.remove(.selected) }
    }

    @ViewBuilder private func section(_ name: String, symbol: String, items: [ConfigItem]) -> some View {
        if !items.isEmpty {
            let available = items.filter { !disabled($0) }
            let count = items.filter(choices.contains).count
            HStack(spacing: 8) {
                Label(name, systemImage: symbol).font(.headline)
                Text("\(count)/\(items.count)").font(.caption.monospacedDigit()).foregroundStyle(Color.mist)
                Spacer()
                if !available.isEmpty {
                    Button(count == available.count ? MLS("取消全選") : MLS("全選")) {
                        change(available, add: count != available.count)
                    }.font(.subheadline.weight(.semibold)).frame(minHeight: 44)
                }
            }
            ForEach(items, id: \.self) { item in
                VStack(alignment: .leading, spacing: 8) {
                    Button { change([item], add: !choices.contains(item)) } label: {
                        HStack(spacing: 12) {
                            let checked = choices.contains(item)
                            Image(systemName: checked ? "checkmark.circle.fill" : "circle").font(.title2)
                                .foregroundStyle(checked ? Color.jade : Color.mist)
                            VStack(alignment: .leading, spacing: 3) {
                                detail(item)
                                if duplicates.contains(item) {
                                    Text("已略過重複項目").font(.caption).foregroundStyle(Color.mist)
                                }
                            }.frame(maxWidth: .infinity, alignment: .leading)
                        }.frame(minHeight: 44).contentShape(Rectangle())
                    }.buttonStyle(.plain).disabled(disabled(item))
                        .accessibilityAddTraits(choices.contains(item) ? .isSelected : [])
                        .accessibilityIdentifier(item.identifier)
                    if case .routing(let i) = item, case .group(let group) = transfer.routing[i] {
                        DisclosureGroup(MLS("查看 %d 個目標", group.count)) {
                            Text(verbatim: group.text).frame(maxWidth: .infinity, alignment: .leading)
                                .font(.footnote.monospaced()).textSelection(.disabled)
                        }.font(.footnote)
                    }
                }.panel(14)
            }
        }
    }

    @ViewBuilder private func detail(_ item: ConfigItem) -> some View {
        switch item {
        case .node(let i):
            let node = transfer.nodes[i]
            Text(verbatim: node.name).font(.headline)
            Text(verbatim: node.kind.uppercased() + " · " + node.host + ":" + String(node.port))
                .font(.footnote).foregroundStyle(Color.mist)
        case .subscription(let i):
            Text(verbatim: URL(string: transfer.subscriptions[i])?.host ?? MLS("HTTPS 訂閱")).font(.headline)
            Text(MLS("訂閱 %d", i + 1)).font(.footnote).foregroundStyle(Color.mist)
        case .routing(let i):
            switch transfer.routing[i] {
            case .group(let group):
                Text(verbatim: group.name).font(.headline)
                Text([group.suffix ? MLS("網域後綴") : MLS("完整網域"), action(group.action),
                      group.enabled ? nil : MLS("已停用")].compactMap { $0 }.joined(separator: " · "))
                    .font(.footnote).foregroundStyle(Color.mist)
            case .line(let line): Text(verbatim: line).font(.footnote.monospaced())
            }
        case .mode: preference(MLS("分流模式"), transfer.mode?.title)
        case .engine: preference(MLS("代理核心"), transfer.engine?.title)
        case .fallback: preference(MLS("其他流量"), action(transfer.fallback ?? "AUTO"))
        case .selected: preference(MLS("目前節點"), transfer.selected.map { transfer.nodes[$0].name })
        }
    }

    private func preference(_ name: String, _ value: String?) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(name).font(.footnote).foregroundStyle(Color.mist)
            Text(verbatim: value ?? "").font(.headline)
        }
    }

    private func action(_ raw: String) -> String {
        switch raw {
        case "PROXY": return MLS("代理")
        case "REJECT": return MLS("封鎖")
        case "DIRECT": return MLS("直連")
        default: return MLS("自動")
        }
    }
}

private extension ConfigItem {
    var canAddWhileConnected: Bool {
        switch self {
        case .node, .subscription: return true
        default: return false
        }
    }

    var identifier: String {
        switch self {
        case .node(let i): return "config.node.\(i)"
        case .subscription(let i): return "config.subscription.\(i)"
        case .routing(let i): return "config.routing.\(i)"
        case .mode: return "config.mode"
        case .fallback: return "config.fallback"
        case .engine: return "config.engine"
        case .selected: return "config.selected"
        }
    }
}
