import SwiftUI
import PhotosUI
import UniformTypeIdentifiers

struct ImportView: View {
    @EnvironmentObject private var app: Client
    @Environment(\.dismiss) private var close
    @Environment(\.dynamicTypeSize) private var textSize
    @FocusState private var editing: Bool
    @State private var link = ""
    @State private var source: String?
    @State private var confirm = false
    @State private var camera = false
    @State private var scanned: String?
    @State private var draft: ImportDraft?
    @State private var batch: ConfigFrames?
    @State private var manual = false
    @State private var manualDraft: ManualNodeForm?
    @State private var previewTask: Task<Void, Never>?
    @State private var pickingFile = false
    @State private var photo: PhotosPickerItem?
    @State private var loading = false
    @State private var reader: Task<Void, Never>?
    @Binding var quickScan: String?
    var quickSource: String = MLS("相機")
    let reviewRules: (RuleGroupModel.Shared) -> Void
    let imported: () -> Void

    private var input: String { source == nil ? link.trimmingCharacters(in: .whitespacesAndNewlines) : link }
    private var locked: Bool { app.busy || loading }
    private var subscription: Bool { input.prefix(8).lowercased() == "https://" }
    private var ruleLink: Bool { RuleGroupModel.Shared.recognizes(input) }
    private var configLink: Bool { ConfigFrames.recognizes(input) }
    private var canAppend: Bool { draft?.canAppend == true }
    private var hasSource: Bool { !app.library.nodes.isEmpty || app.library.url != nil }
    private var host: String? {
        guard subscription, input.utf8.count <= 8192, !input.contains(where: \.isWhitespace),
              let url = URL(string: input), url.user == nil, url.password == nil,
              let host = url.host, !host.isEmpty else { return nil }
        return host
    }

    @ViewBuilder var body: some View {
        if let batch, batch.complete {
            ConfigImport(batch: batch, cancel: { self.batch = nil }) {
                imported()
                close()
            }
        } else {
            importer
        }
    }
    private var importer: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                if let batch {
                    VStack(alignment: .leading, spacing: 8) {
                        ConfigProgress(batch: batch)
                        Button("重新開始") { self.batch = nil }.disabled(locked)
                    }.panel()
                }
                if let draft {
                    ImportPreview(draft: draft)
                    if draft.single != nil {
                        singleNodeActions(draft)
                    } else {
                        reviewActions(draft)
                    }
                } else {
                    entry
                    if batch == nil { manualEntry }
                }
                VStack(alignment: .leading, spacing: 12) {
                    Text("其他匯入方式").font(.subheadline.bold()).foregroundStyle(Color.mist)
                    let columns = textSize.isAccessibilitySize ? 1 : 3
                    LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 10), count: columns), spacing: 10) {
                        Button { editing = false; camera = true } label: {
                            tile(MLS("掃描"), icon: "viewfinder", tint: .jade)
                        }.accessibilityLabel("掃描 QR 碼").accessibilityIdentifier("import.scanAgain")
                        PhotosPicker(selection: $photo, matching: .images, preferredItemEncoding: .current) {
                            tile(MLS("相片"), icon: "photo.on.rectangle.angled", tint: .lavender)
                        }.accessibilityLabel("從相片辨識 QR 碼")
                        Button { editing = false; pickingFile = true } label: {
                            tile(MLS("檔案"), icon: "doc.text", tint: .lavender)
                        }.accessibilityLabel("從檔案匯入節點")
                    }.buttonStyle(.plain).disabled(locked)
                }
                VStack(alignment: .leading, spacing: 10) {
                    Label("匯入前先確認來源", systemImage: "lock.shield")
                        .font(.subheadline.bold()).foregroundStyle(Color.jade)
                    Text("掃描或貼上不會自動連線。支援規則群組、節點分享連結、Base64、Clash YAML 與 JSON，檔案上限 2 MiB。")
                    Text("若要保留至下次開啟，匯入後請在「總覽」或「節點」按「儲存到鑰匙圈」。")
                }.font(.footnote).foregroundStyle(Color.mist).lineSpacing(3).padding(.horizontal, 4)
                if batch == nil {
                    NavigationLink { ConfigExport() } label: {
                        Label("加密分享設定", systemImage: "lock.rectangle.stack").frame(minHeight: 44)
                    }
                }
            }.frame(maxWidth: 590).padding(18).frame(maxWidth: .infinity)
        }
        .scrollDismissesKeyboard(.interactively)
        .background(Color.night)
        .navigationTitle("匯入節點或規則")
        .onChange(of: app.busy, initial: true) { _, busy in
            guard !busy, let value = quickScan else { return }
            quickScan = nil
            receive(value, via: quickSource)
        }
        .sheet(isPresented: $camera, onDismiss: receiveScan) {
            ImportScanner(batch: batch) { text in
                scanned = text
                camera = false
            }
        }
        .sheet(isPresented: $manual) {
            ManualNode(initial: manualDraft ?? ManualNodeForm()) { form, result in
                link = ""
                source = nil
                manualDraft = form
                draft = result
                manual = false
            }.presentationBackground(Color.night)
        }
        .fileImporter(isPresented: $pickingFile, allowedContentTypes: [.data]) { result in
            switch result {
            case .success(let url):
                prepare(MLS("檔案")) { try await ImportSource.readFile(url) }
            case .failure(let error):
                if (error as NSError).code != NSUserCancelledError { app.message = MLS("無法開啟檔案。") }
            }
        }
        .onChange(of: photo) { _, item in
            guard let item else { return }
            photo = nil
            prepare(MLS("相片")) { try await ImportSource.readPhoto(item) }
        }
        .onDisappear { reader?.cancel(); reader = nil; previewTask?.cancel() }
        .alert("未能匯入", isPresented: Binding(get: { app.message != nil }, set: { if !$0 { app.message = nil } })) {
            Button("好", role: .cancel) {}
        } message: { Text(app.message ?? "") }
        .confirmationDialog(canAppend ? MLS("如何加入這些節點？") : MLS("以匯入內容取代目前的節點列表？"),
                            isPresented: $confirm, titleVisibility: .visible) {
            if canAppend {
                Button("加入現有列表") { load(.addOnly) }
            }
            Button("確認取代", role: .destructive) { load(.replace) }
            Button("取消", role: .cancel) {}
        } message: {
            if canAppend {
                Text(MLS("加入會保留目前的 %d 個節點。取代會移除原有列表及訂閱來源。", app.library.nodes.count))
            } else {
                Text(MLS("將取代目前的 %d 個節點與訂閱來源。鑰匙圈副本不會自動更新。", app.library.nodes.count))
            }
        }
    }

    private var manualEntry: some View {
        Button {
            editing = false
            previewTask?.cancel()
            manual = true
        } label: {
            HStack(spacing: 14) {
                Image(systemName: "square.and.pencil").font(.title3.weight(.semibold))
                    .foregroundStyle(Color.jade).frame(width: 44, height: 44)
                    .background(Color.jade.opacity(0.12), in: Circle())
                VStack(alignment: .leading, spacing: 4) {
                    Text("手動新增節點").font(.headline)
                    Text("填入伺服器、連接埠和認證資料").font(.footnote).foregroundStyle(Color.mist)
                }
                Spacer(minLength: 0)
                Image(systemName: "chevron.right").font(.subheadline.bold()).foregroundStyle(Color.mist)
            }.panel(16).contentShape(Rectangle())
        }.buttonStyle(.plain).disabled(locked)
            .accessibilityLabel("手動新增節點").accessibilityIdentifier("import.manual")
    }

    private var entry: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Label("訂閱、分享連結或加密設定", systemImage: "link").font(.headline)
                Spacer()
                if loading { ProgressView().tint(.jade) }
            }
            HStack(spacing: 10) {
                if let source {
                    Image(systemName: "checkmark.circle.fill").foregroundStyle(Color.jade)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(MLS("已從%@讀取", source)).font(.subheadline.bold())
                        Text(ByteCountFormatter.string(fromByteCount: Int64(link.utf8.count), countStyle: .file))
                            .font(.caption.monospacedDigit()).foregroundStyle(Color.mist)
                    }.frame(maxWidth: .infinity, alignment: .leading)
                } else {
                    SecureField("貼上訂閱或分享連結", text: $link)
                        .textInputAutocapitalization(.never).autocorrectionDisabled()
                        .keyboardType(.URL).focused($editing).privacySensitive()
                        .textContentType(.none).submitLabel(.done)
                        .onSubmit { editing = false }
                }
                if !link.isEmpty {
                    Button { source = nil; link = "" } label: {
                        Image(systemName: "xmark.circle.fill").foregroundStyle(Color.mist).frame(width: 44, height: 44)
                    }.accessibilityLabel("清除待匯入內容")
                }
            }
            .padding(.leading, 14).padding(.trailing, 4).frame(minHeight: 58)
            .background(Color.night, in: RoundedRectangle(cornerRadius: 15))
            .overlay(RoundedRectangle(cornerRadius: 15).stroke(editing ? Color.lavender : Color.white.opacity(0.08)))
            .disabled(locked)

            if !input.isEmpty {
                Label(configLink ? MLS("加密設定") : (host ?? (subscription ? MLS("請檢查訂閱網址") : ruleLink ? MLS("匯入規則群組") : MLS("在本機解析節點"))),
                      systemImage: subscription ? "globe" : "doc.text.magnifyingglass")
                    .font(.footnote.weight(.medium)).foregroundStyle(Color.mist)
                    .privacySensitive().textSelection(.disabled)
            }
            let layout = textSize.isAccessibilitySize ? AnyLayout(VStackLayout(spacing: 12)) : AnyLayout(HStackLayout(spacing: 12))
            layout {
                PasteButton(supportedContentTypes: [.plainText, .url]) { items in
                    prepare(MLS("剪貼簿")) { try await ImportSource.readPaste(items) }
                }
                .buttonBorderShape(.capsule).controlSize(.large).buttonStyle(.bordered)
                .tint(.lavender).disabled(locked).accessibilityHint("只讀取連結或文字，仍需確認匯入")
                let unavailable = locked || input.isEmpty
                Button {
                    editing = false
                    preview()
                } label: {
                    HStack(spacing: 7) {
                        if app.busy { ProgressView().tint(.night) }
                        Text(app.busy ? MLS("解析中") : configLink ? MLS("加密設定") : subscription ? MLS("下載並預覽") : ruleLink ? MLS("預覽規則") : MLS("預覽節點"))
                        if !app.busy { Image(systemName: "arrow.right") }
                    }.font(.subheadline.bold()).padding(.horizontal, 8)
                        .frame(maxWidth: .infinity, minHeight: 48)
                        .background(Color.lavender, in: Capsule()).foregroundStyle(Color.night)
                }.buttonStyle(.plain).disabled(unavailable).opacity(unavailable ? 0.45 : 1)
            }
        }.panel()
    }

    private func tile(_ title: String, icon: String, tint: Color) -> some View {
        VStack(spacing: 11) {
            Image(systemName: icon).font(.title2.weight(.medium)).foregroundStyle(tint)
                .frame(width: 44, height: 44).background(tint.opacity(0.1), in: Circle())
            Text(title).font(.subheadline.weight(.semibold)).foregroundStyle(.white)
        }.frame(maxWidth: .infinity).padding(.vertical, 16)
            .background(Color.plate, in: RoundedRectangle(cornerRadius: 20))
            .overlay(RoundedRectangle(cornerRadius: 20).stroke(.white.opacity(0.075)))
            .contentShape(Rectangle())
    }

    private func prepare(_ origin: String, read: @escaping () async throws -> String) {
        guard !locked else { return }
        editing = false
        loading = true
        reader = Task {
            defer { loading = false; reader = nil }
            do {
                let value = try await read()
                if !Task.isCancelled { receive(value, via: origin) }
            } catch {
                guard !Task.isCancelled else { return }
                app.message = (error as? ImportSource.Failure)?.message ?? MLS("無法讀取%@，請換一個來源再試。", origin)
            }
        }
    }

    private func receive(_ text: String, via origin: String) {
        guard !app.busy else { return }
        guard text.utf8.count <= ImportSource.limit else { app.message = MLS("匯入內容超過 2 MiB。"); return }
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines.union(CharacterSet(charactersIn: "\u{feff}")))
        guard !clean.isEmpty else { app.message = MLS("未找到可匯入的文字。"); return }
        source = origin
        manualDraft = nil
        draft = nil
        link = clean
        if !clean.lowercased().hasPrefix("https://") { preview(clean) }
    }

    private func receiveScan() {
        guard let value = scanned else { return }
        scanned = nil
        receive(value, via: MLS("相機"))
    }

    private func preview(_ received: String? = nil) {
        let payload = received ?? input
        guard !app.busy, !payload.isEmpty else { return }
        guard payload.utf8.count <= ImportSource.limit else { app.message = MLS("匯入內容超過 2 MiB。"); return }
        previewTask?.cancel()
        if ConfigFrames.recognizes(payload) || batch != nil {
            let prior = batch?.frames ?? []
            loading = true
            previewTask = Task {
                defer { loading = false }
                do {
                    let next = try await Task.detached(priority: .userInitiated) {
                        try ConfigFrames.collect(payload, after: prior)
                    }.value
                    guard !Task.isCancelled else { return }
                    link = ""
                    source = nil
                    batch = next
                } catch {
                    if !Task.isCancelled { app.message = (error as? EngineBridge.Failure)?.reason ?? MLS("無效的加密設定碼。") }
                }
            }
            return
        }
        if RuleGroupModel.Shared.recognizes(payload) {
            do { reviewRules(try RuleGroupModel.Shared.decode(payload)) }
            catch { app.message = MLS("規則群組分享內容無效、版本不相容或超過 1,800 位元組。") }
            return
        }
        if payload.prefix(7).lowercased() == "http://" ||
            (payload.prefix(8).lowercased() == "https://" && (received != nil || host == nil)) {
            app.message = MLS("請提供有效的 HTTPS 訂閱網址。")
            return
        }
        previewTask = Task {
            guard !Task.isCancelled else { return }
            let next = await app.previewImport(payload)
            guard !Task.isCancelled, payload == input else { return }
            draft = next
        }
    }

    private var modeHint: String {
        switch app.library.mode {
        case .direct: return MLS("目前為直連模式，選用節點後仍會直連。要使用代理，請在總覽切換至全域或規則。")
        case .rule: return MLS("目前為規則模式，只有符合代理規則的流量會使用此節點。")
        case .proxy: return MLS("目前為全域模式。選用節點後，按「啟動 VPN」才會連線。")
        }
    }

    private func singleNodeActions(_ draft: ImportDraft) -> some View {
        let existing = draft.existing
        let current = app.library.current
        let selected = existing != nil && existing?.id == current?.id
        let full = existing == nil && app.library.nodes.count >= 512
        let canAddOnly = draft.canAppend && current != nil
        let selectLabel = existing == nil ? MLS("加入並選用") : MLS("選用現有節點")
        return VStack(alignment: .leading, spacing: 12) {
            if let existing {
                Label(selected ? MLS("已選用「%@」。", existing.name) :
                        MLS("清單已有「%@」，選用時會保留原有名稱。", existing.name),
                      systemImage: "checkmark.circle").privacySensitive()
            } else if app.library.url != nil {
                Label("加入的節點會保留在訂閱旁，不會取代訂閱。", systemImage: "pin")
            }
            if full {
                Label("清單已滿，請先移除不再使用的節點。", systemImage: "exclamationmark.triangle")
                    .foregroundStyle(Color.orange)
            } else if app.active && !selected {
                Label("目前連線不會改變。請先中斷連線再選用其他節點。", systemImage: "lock")
            } else {
                Label(modeHint, systemImage: app.library.mode.icon)
                    .foregroundStyle(app.library.mode == .direct ? Color.orange : Color.mist)
                    .accessibilityIdentifier("import.modeHint")
            }
            if selected || !full && (!app.active || canAddOnly) {
                Button {
                    if selected { imported(); close() }
                    else { load(app.active ? .addOnly : .selectSingle) }
                } label: {
                    Label(selected ? MLS("完成") : app.active ? MLS("只加入") : selectLabel,
                          systemImage: selected ? "checkmark" : app.active ? "plus" : "checkmark.circle.fill")
                        .font(.headline).frame(maxWidth: .infinity, minHeight: 50)
                        .background(Color.lavender, in: Capsule()).foregroundStyle(Color.night)
                }.buttonStyle(.plain).accessibilityIdentifier("import.commit")
            }
            HStack {
                cancelPreview
                if manualDraft != nil {
                    Spacer()
                    Button("修改欄位") { manual = true }.frame(minHeight: 44)
                }
                if canAddOnly && !app.active {
                    Spacer()
                    Button("只加入") { load(.addOnly) }.frame(minHeight: 44)
                        .accessibilityIdentifier("import.addOnly")
                }
            }.font(.subheadline.weight(.medium)).frame(maxWidth: .infinity)
        }.font(.footnote).foregroundStyle(Color.mist).disabled(locked)
    }

    private var cancelPreview: some View {
        Button("取消預覽") { draft = nil; manualDraft = nil; link = ""; source = nil }.frame(minHeight: 44)
    }

    private func reviewActions(_ draft: ImportDraft) -> some View {
        VStack(spacing: 10) {
            if app.active && !canAppend {
                Label("中斷連線後才可取代目前設定。", systemImage: "lock")
                    .font(.footnote).foregroundStyle(Color.mist)
            } else if hasSource {
                Text(canAppend ? (app.library.url == nil ? MLS("加入會保留原本的 %d 個節點。", app.library.nodes.count) :
                     MLS("加入會保留訂閱。手動新增的節點會標為「本機編輯」，更新同一訂閱時仍會保留。")) :
                     MLS("取代將移除原有的 %d 個節點及訂閱來源。", app.library.nodes.count))
                    .font(.footnote).foregroundStyle(Color.mist)
            }
            Button {
                if !hasSource { load(.replace) }
                else if canAppend { load(.addOnly) }
                else { confirm = true }
            } label: {
                Label(!hasSource ? MLS("確認匯入") : canAppend ? MLS("加入 %d 個新節點", draft.added) : MLS("取代目前清單…"),
                      systemImage: canAppend ? "plus.circle.fill" : "checkmark.circle.fill")
                    .font(.headline).frame(maxWidth: .infinity, minHeight: 50)
                    .background(Color.lavender, in: Capsule()).foregroundStyle(Color.night)
            }.buttonStyle(.plain).accessibilityIdentifier("import.commit")
                .disabled(app.active && !canAppend).opacity(app.active && !canAppend ? 0.45 : 1)
            HStack {
                cancelPreview
                if canAppend && !app.active {
                    Spacer()
                    Button("改為取代…", role: .destructive) { confirm = true }.frame(minHeight: 44)
                }
            }.font(.subheadline.weight(.medium))
        }.disabled(locked)
    }

    private func load(_ action: ImportDraft.Action) {
        guard !locked, let draft else { return }
        if app.commitImport(draft, action: action) {
            manualDraft = nil
            link = ""
            source = nil
            self.draft = nil
            imported()
            close()
        }
    }
}
