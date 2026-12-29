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
    @State private var manual = false
    @State private var manualDraft: ManualNodeForm?
    @State private var previewTask: Task<Void, Never>?
    @State private var pickingFile = false
    @State private var photo: PhotosPickerItem?
    @State private var loading = false
    @State private var reader: Task<Void, Never>?
    @Binding var quickScan: String?
    let imported: () -> Void

    private var input: String { source == nil ? link.trimmingCharacters(in: .whitespacesAndNewlines) : link }
    private var locked: Bool { app.locked || loading }
    private var subscription: Bool { input.prefix(8).lowercased() == "https://" }
    private var canAppend: Bool { draft?.canAppend == true }
    private var hasSource: Bool { !app.library.nodes.isEmpty || app.library.url != nil }
    private var host: String? {
        guard subscription, input.utf8.count <= 8192, !input.contains(where: \.isWhitespace),
              let url = URL(string: input), url.user == nil, url.password == nil,
              let host = url.host, !host.isEmpty else { return nil }
        return host
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                if let draft {
                    ImportPreview(draft: draft)
                    reviewActions(draft)
                } else {
                    entry
                    manualEntry
                }
                VStack(alignment: .leading, spacing: 12) {
                    Text("其他匯入方式").font(.subheadline.bold()).foregroundStyle(Color.mist)
                    let columns = textSize.isAccessibilitySize ? 1 : 3
                    LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 10), count: columns), spacing: 10) {
                        Button { editing = false; camera = true } label: {
                            tile("掃描", icon: "viewfinder", tint: .jade)
                        }.accessibilityLabel("掃描 QR 碼").accessibilityIdentifier("import.scanAgain")
                        PhotosPicker(selection: $photo, matching: .images, preferredItemEncoding: .current) {
                            tile("相片", icon: "photo.on.rectangle.angled", tint: .lavender)
                        }.accessibilityLabel("從相片辨識 QR 碼")
                        Button { editing = false; pickingFile = true } label: {
                            tile("檔案", icon: "doc.text", tint: .lavender)
                        }.accessibilityLabel("從檔案匯入節點")
                    }.buttonStyle(.plain).disabled(locked)
                }
                VStack(alignment: .leading, spacing: 10) {
                    Label("匯入前先確認來源", systemImage: "lock.shield")
                        .font(.subheadline.bold()).foregroundStyle(Color.jade)
                    Text("掃描或貼上不會自動連線。支援分享連結、Base64、Clash YAML 與 JSON，檔案上限 2 MiB。")
                    Text("若要保留至下次開啟，匯入後請在「總覽」或「節點」按「儲存到鑰匙圈」。")
                }.font(.footnote).foregroundStyle(Color.mist).lineSpacing(3).padding(.horizontal, 4)
            }.frame(maxWidth: 590).padding(18).frame(maxWidth: .infinity)
        }
        .scrollDismissesKeyboard(.interactively)
        .background(Color.night)
        .navigationTitle("匯入節點")
        .onAppear {
            guard let value = quickScan else { return }
            quickScan = nil
            receive(value, via: "相機")
        }
        .sheet(isPresented: $camera, onDismiss: receiveScan) {
            ImportScanner { text in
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
                prepare("檔案") { try await ImportSource.readFile(url) }
            case .failure(let error):
                if (error as NSError).code != NSUserCancelledError { app.message = "無法開啟檔案。" }
            }
        }
        .onChange(of: photo) { _, item in
            guard let item else { return }
            photo = nil
            prepare("相片") { try await ImportSource.readPhoto(item) }
        }
        .onDisappear { reader?.cancel(); reader = nil; previewTask?.cancel() }
        .alert("未能匯入", isPresented: Binding(get: { app.message != nil }, set: { if !$0 { app.message = nil } })) {
            Button("好", role: .cancel) {}
        } message: { Text(app.message ?? "") }
        .confirmationDialog(canAppend ? "如何加入這些節點？" : "以匯入內容取代目前的節點列表？",
                            isPresented: $confirm, titleVisibility: .visible) {
            if canAppend {
                Button("加入現有列表") { load(append: true) }
            }
            Button("確認取代", role: .destructive) { load() }
            Button("取消", role: .cancel) {}
        } message: {
            if canAppend {
                Text("加入會保留目前的 \(app.library.nodes.count) 個節點。取代會移除原有列表及訂閱來源。")
            } else {
                Text("將取代目前的 \(app.library.nodes.count) 個節點與訂閱來源。鑰匙圈副本不會自動更新。")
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
                Label("訂閱或分享連結", systemImage: "link").font(.headline)
                Spacer()
                if loading { ProgressView().tint(.jade) }
            }
            HStack(spacing: 10) {
                if let source {
                    Image(systemName: "checkmark.circle.fill").foregroundStyle(Color.jade)
                    VStack(alignment: .leading, spacing: 4) {
                        Text("已從\(source)讀取").font(.subheadline.bold())
                        Text(ByteCountFormatter.string(fromByteCount: Int64(link.utf8.count), countStyle: .file))
                            .font(.caption.monospacedDigit()).foregroundStyle(Color.mist)
                    }.frame(maxWidth: .infinity, alignment: .leading)
                } else {
                    SecureField("貼上 HTTPS 網址或節點", text: $link)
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
                Label(host ?? (subscription ? "請檢查訂閱網址" : "在本機解析節點"), systemImage: subscription ? "globe" : "doc.text.magnifyingglass")
                    .font(.footnote.weight(.medium)).foregroundStyle(Color.mist)
                    .privacySensitive().textSelection(.disabled)
            }
            let layout = textSize.isAccessibilitySize ? AnyLayout(VStackLayout(spacing: 12)) : AnyLayout(HStackLayout(spacing: 12))
            layout {
                PasteButton(supportedContentTypes: [.plainText, .url]) { items in
                    prepare("剪貼簿") { try await ImportSource.readPaste(items) }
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
                        Text(app.busy ? "解析中" : subscription ? "下載並預覽" : "預覽節點")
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
                app.message = (error as? ImportSource.Failure)?.message ?? "無法讀取\(origin)，請換一個來源再試。"
            }
        }
    }

    private func receive(_ text: String, via origin: String) {
        guard !app.locked else { return }
        guard text.utf8.count <= ImportSource.limit else { app.message = "匯入內容超過 2 MiB。"; return }
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines.union(CharacterSet(charactersIn: "\u{feff}")))
        guard !clean.isEmpty else { app.message = "未找到可匯入的文字。"; return }
        source = origin
        manualDraft = nil
        draft = nil
        link = clean
        if !clean.lowercased().hasPrefix("https://") { preview(clean) }
    }

    private func receiveScan() {
        guard let value = scanned else { return }
        scanned = nil
        receive(value, via: "相機")
    }

    private func preview(_ received: String? = nil) {
        let payload = received ?? input
        guard !app.locked, !payload.isEmpty else { return }
        guard payload.utf8.count <= ImportSource.limit else { app.message = "匯入內容超過 2 MiB。"; return }
        if payload.prefix(7).lowercased() == "http://" ||
            (payload.prefix(8).lowercased() == "https://" && (received != nil || host == nil)) {
            app.message = "請提供有效的 HTTPS 訂閱網址。"
            return
        }
        previewTask?.cancel()
        previewTask = Task {
            guard !Task.isCancelled else { return }
            let next = await app.previewImport(payload)
            guard !Task.isCancelled, payload == input else { return }
            draft = next
        }
    }

    private func reviewActions(_ draft: ImportDraft) -> some View {
        VStack(spacing: 10) {
            if hasSource {
                Text(canAppend ? (app.library.url == nil ? "加入會保留原本的 \(app.library.nodes.count) 個節點。" :
                     "加入會保留訂閱。手動新增的節點會標為「本機編輯」，更新同一訂閱時仍會保留。") :
                     "取代將移除原有的 \(app.library.nodes.count) 個節點及訂閱來源。")
                    .font(.footnote).foregroundStyle(Color.mist)
            }
            Button {
                if !hasSource { load() }
                else if canAppend { load(append: true) }
                else { confirm = true }
            } label: {
                Label(!hasSource ? "確認匯入" : canAppend ? "加入 \(draft.added) 個新節點" : "取代目前清單…",
                      systemImage: canAppend ? "plus.circle.fill" : "checkmark.circle.fill")
                    .font(.headline).frame(maxWidth: .infinity, minHeight: 50)
                    .background(Color.lavender, in: Capsule()).foregroundStyle(Color.night)
            }.buttonStyle(.plain).accessibilityIdentifier("import.commit")
            HStack {
                Button("取消預覽") { self.draft = nil; manualDraft = nil; link = ""; source = nil }.frame(minHeight: 44)
                if manualDraft != nil {
                    Spacer()
                    Button("修改欄位") { manual = true }.frame(minHeight: 44)
                }
                if canAppend {
                    Spacer()
                    Button("改為取代…", role: .destructive) { confirm = true }.frame(minHeight: 44)
                }
            }.font(.subheadline.weight(.medium))
        }.disabled(locked)
    }

    private func load(append: Bool = false) {
        guard !locked, let draft, !append || canAppend else { return }
        if app.commitImport(draft, append: append) {
            manualDraft = nil
            link = ""
            source = nil
            self.draft = nil
            imported()
            close()
        }
    }
}
