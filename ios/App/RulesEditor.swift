import SwiftUI
import UniformTypeIdentifiers

let ruleBackground = Color(red: 0.071, green: 0.075, blue: 0.106)
let ruleSurface = Color(red: 0.106, green: 0.11, blue: 0.149)
let ruleAccent = Color(red: 0.702, green: 0.667, blue: 1)
let ruleMint = Color(red: 0.435, green: 0.87, blue: 0.761)
private let ruleKinds = ["DOMAIN": "完整網域", "DOMAIN-KEYWORD":"網域關鍵字", "DOMAIN-SUFFIX": "網域後綴", "IP-CIDR": "IPv4 網段", "IP-CIDR6": "IPv6 網段"]
private let ruleActions = ["DIRECT": "直連", "PROXY": "代理", "REJECT": "封鎖", "BLOCK": "封鎖"]

private struct RuleLine: Identifiable {
    let id = UUID()
    let text: String
    var proposed = false
    var comment: Bool { text.hasPrefix("#") }
    var parts: [String] {
        text.components(separatedBy: ",").map { $0.trimmingCharacters(in: .whitespaces) }
    }

    static func lines(_ text: String, proposed: Bool = false) -> [Self] {
        text.drop(while: { $0 == "\u{feff}" }).split(whereSeparator: \.isNewline).compactMap {
            let line = $0.trimmingCharacters(in: .whitespaces)
            return line.isEmpty ? nil : Self(text: line, proposed: proposed)
        }
    }

    var valid: Bool {
        comment || (try? EngineBridge.command(["op":"validate","input":text])) != nil
    }
}

private struct RuleChange: Identifiable {
    let id = UUID()
    var original: RuleLine?
    var batch = false
}

struct RulesEditor: View {
    let initial: String
    let draft: String
    let save: (String) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var lines: [RuleLine]
    @State private var change: RuleChange?
    @State private var tool: RuleTool?
    @State private var mode: EditMode = .inactive
    @State private var pickingFile = false
    @State private var reading: URL?
    @State private var preview: RuleFile.Preview?
    @State private var exporting = false
    @State private var document: RuleDocument?
    @State private var fileError: String?

    init(initial: String, draft: String, save: @escaping (String) -> Void) {
        self.initial = initial
        self.draft = draft
        self.save = save
        _lines = State(initialValue: RuleLine.lines(draft, proposed: true) + RuleLine.lines(initial))
    }

    private func issue(_ rows: [RuleLine]) -> String? {
        let text = rows.map(\.text).joined(separator: "\n")
        guard text.utf8.count <= 128 * 1024 else { return "規則總長度超過 128 KiB。" }
        do {
            _ = try EngineBridge.command(["op":"validate","input":text])
            return nil
        } catch { return error.localizedDescription }
    }

    private var fileControls: some View {
        HStack(spacing: 12) {
            Button { pickingFile = true } label: {
                Label("匯入規則檔", systemImage: "square.and.arrow.down")
                    .frame(maxWidth: .infinity, minHeight: 44)
            }
            .accessibilityIdentifier("rules.import")
            Divider()
            Button {
                do {
                    document = RuleDocument(text: try RuleFile.exportText(lines.map(\.text)))
                    exporting = true
                } catch { fileError = error.localizedDescription }
            } label: {
                Label("匯出規則檔", systemImage: "square.and.arrow.up")
                    .frame(maxWidth: .infinity, minHeight: 44)
            }
            .disabled(!lines.contains { !$0.comment })
            .accessibilityIdentifier("rules.export")
        }
        .font(.subheadline.weight(.medium)).buttonStyle(.borderless)
        .listRowInsets(EdgeInsets(top: 3, leading: 10, bottom: 3, trailing: 10))
        .disabled(mode.isEditing)
    }

    private func readFile(_ url: URL) async {
        let current = lines.map(\.text)
        defer { if !Task.isCancelled { reading = nil } }
        do {
            let plan = try await Task.detached(priority: .userInitiated) {
                try RuleFile.preview(url, rules: current)
            }.value
            guard !Task.isCancelled else { return }
            preview = plan
        } catch {
            if !Task.isCancelled { fileError = error.localizedDescription }
        }
    }

    private func row(_ item: RuleLine, number: Int?, listValid: Bool) -> some View {
        let parts = item.parts
        let valid = listValid || item.valid
        let action = parts.last?.uppercased() ?? ""
        let color: Color = action == "PROXY" ? ruleAccent : action == "DIRECT" ? ruleMint : .orange
        return Button {
            change = RuleChange(original: item, batch: item.comment || !valid)
        } label: {
            HStack(spacing: 12) {
                if item.comment || parts.count != 3 || !valid {
                    Text(item.text).lineLimit(2).foregroundStyle(item.comment ? Color.secondary : .orange)
                } else {
                    VStack(alignment: .leading, spacing: 5) {
                        Text(parts[1]).font(.subheadline.weight(.medium)).lineLimit(2)
                        HStack {
                            if let number { Text("#\(number)").monospacedDigit().foregroundStyle(.secondary) }
                            Text(ruleKinds[parts[0].uppercased()] ?? parts[0]).foregroundStyle(.secondary)
                            if item.proposed { Text("HAR 草稿").foregroundStyle(ruleAccent) }
                        }.font(.caption)
                    }
                    Spacer(minLength: 4)
                    Text(ruleActions[action] ?? action).font(.caption.bold()).foregroundStyle(color)
                        .padding(.horizontal, 10).padding(.vertical, 5)
                        .background(color.opacity(0.12), in: Capsule())
                }
                if !mode.isEditing {
                    Image(systemName: "chevron.right").font(.caption2.bold()).foregroundStyle(.tertiary)
                }
            }.padding(.vertical, 5).contentShape(Rectangle())
        }.buttonStyle(.plain)
    }

    var body: some View {
        let warning = issue(lines)
        let numbers = Dictionary(uniqueKeysWithValues: lines.filter { !$0.comment }
            .enumerated().map { ($0.element.id, $0.offset + 1) })
        List {
            Section {
                RuleShortcuts { tool = $0 }.disabled(mode.isEditing)
                    .listRowInsets(EdgeInsets(top: 2, leading: 6, bottom: 2, trailing: 6))
                VStack(alignment: .leading, spacing: 12) {
                    Label("由上而下，優先使用第一條符合的規則", systemImage: "arrow.down")
                        .font(.subheadline.weight(.medium))
                    Text("未命中時，區域網路直連，其餘走代理。下次以規則模式連線時，只套用至經過 MimoTrip 的流量。")
                        .font(.footnote).foregroundStyle(.secondary)
                    if lines.contains(where: \.proposed) {
                        Text("已將 HAR 草稿放在最前面。點選可修改，確認儲存才會加入。")
                            .font(.footnote).foregroundStyle(ruleAccent)
                    }
                    HStack {
                        Button { change = RuleChange() } label: { Label("新增規則", systemImage: "plus") }
                            .buttonStyle(.borderedProminent).foregroundStyle(ruleBackground)
                        Button { change = RuleChange(batch: true) } label: { Label("批次貼上", systemImage: "doc.on.clipboard") }
                            .buttonStyle(.bordered)
                    }.disabled(mode.isEditing)
                    if let warning { Text(warning).font(.footnote).foregroundStyle(.orange) }
                }.padding(.vertical, 6)
                fileControls
            }.listRowBackground(ruleSurface)
            Section {
                if lines.isEmpty { Text("尚無自訂規則").foregroundStyle(.secondary) }
                ForEach(lines) { item in row(item, number: numbers[item.id], listValid: warning == nil) }
                    .onDelete { lines.remove(atOffsets: $0) }
                    .onMove { lines.move(fromOffsets: $0, toOffset: $1) }
            } header: {
                HStack {
                    Text("自訂規則 · \(numbers.count)")
                    Spacer()
                    Button(mode.isEditing ? "完成" : "排序與刪除") {
                        withAnimation { mode = mode.isEditing ? .inactive : .active }
                    }.disabled(lines.isEmpty && !mode.isEditing)
                }
            }
            .listRowBackground(ruleSurface)
        }
        .disabled(reading != nil)
        .overlay {
            if reading != nil {
                ProgressView("檢查規則檔…").padding().background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16))
            }
        }
        .environment(\.editMode, $mode)
        .scrollContentBackground(.hidden).background(ruleBackground)
        .preferredColorScheme(.dark).tint(ruleAccent)
        .navigationTitle("分流規則").navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .confirmationAction) {
                Button("確認儲存") {
                    save(lines.map(\.text).joined(separator: "\n"))
                    dismiss()
                }.disabled(warning != nil || reading != nil)
            }
        }
        .fileImporter(isPresented: $pickingFile, allowedContentTypes: [.data]) { result in
            do { reading = try result.get() }
            catch { if (error as NSError).code != NSUserCancelledError { fileError = "未能打開規則檔。" } }
        }
        .task(id: reading) {
            if let reading { await readFile(reading) }
        }
        .fileExporter(isPresented: $exporting, document: document, contentType: .plainText,
                      defaultFilename: "MimoTrip-rules.txt") { result in
            document = nil
            if case .failure(let error) = result, (error as NSError).code != NSUserCancelledError {
                fileError = "未能匯出規則檔，請確認儲存位置可寫入。"
            }
        }
        .alert("規則檔未套用", isPresented: Binding(get: { fileError != nil }, set: { if !$0 { fileError = nil } })) {
            Button("好", role: .cancel) {}
        } message: { Text(fileError ?? "") }
        .sheet(item: $preview) { plan in
            RuleFileReview(plan: plan) {
                lines.append(contentsOf: plan.additions.map { RuleLine(text: $0) })
            }
        }
        .sheet(item: $change) { edit in
            RuleForm(change: edit) { additions in
                var result = lines
                if let original = edit.original, let index = result.firstIndex(where: { $0.id == original.id }) {
                    result.replaceSubrange(index...index, with: additions)
                } else {
                    result.append(contentsOf: additions)
                }
                if let message = issue(result) { return message }
                lines = result
                return nil
            }
        }
        .sheet(item: $tool) { selected in
            RuleToolSheet(tool: selected, rules: lines.map(\.text)) { additions, first in
                var result = lines
                let staged = additions.map { RuleLine(text: $0) }
                result.insert(contentsOf: staged, at: first ? 0 : result.count)
                if let message = issue(result) { return message }
                lines = result
                return nil
            }
        }
    }
}

private struct RuleDocument: FileDocument {
    static let readableContentTypes: [UTType] = [.plainText]
    let text: String

    init(text: String) { self.text = text }
    init(configuration: ReadConfiguration) throws {
        guard let data = configuration.file.regularFileContents, data.count <= RuleFile.limit,
              let value = String(data: data, encoding: .utf8) else { throw CocoaError(.fileReadCorruptFile) }
        text = value
    }
    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: Data(text.utf8))
    }
}

private struct RuleFileReview: View {
    let plan: RuleFile.Preview
    let append: () -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            List {
                Section {
                    Label(plan.name, systemImage: "doc.text").lineLimit(2)
                    LabeledContent("保留現有規則", value: "\(plan.existingCount)")
                    LabeledContent("略過重複規則", value: "\(plan.duplicates)")
                    LabeledContent("加入清單末尾", value: "\(plan.additions.count)").foregroundStyle(ruleMint)
                } footer: {
                    Text(plan.additions.isEmpty ? "規則已存在，不需再次匯入。" :
                         "第一條符合的規則優先。可在下一頁調整順序，按「確認儲存」才會套用。")
                }
                .listRowBackground(ruleSurface)
                if !plan.additions.isEmpty {
                    Section("將新增的規則") {
                        ForEach(plan.additions.indices, id: \.self) { index in
                            Text(plan.additions[index]).font(.footnote.monospaced())
                        }
                    }.listRowBackground(ruleSurface)
                }
            }
            .scrollContentBackground(.hidden).background(ruleBackground)
            .navigationTitle("匯入預覽").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(plan.additions.isEmpty ? "完成" : "取消") { dismiss() }
                }
                if !plan.additions.isEmpty {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("加入 \(plan.additions.count) 條") { append(); dismiss() }
                    }
                }
            }
        }.preferredColorScheme(.dark).tint(ruleAccent)
    }
}

private struct RuleForm: View {
    let change: RuleChange
    let apply: ([RuleLine]) -> String?
    @Environment(\.dismiss) private var dismiss
    @State private var kind = "DOMAIN-SUFFIX"
    @State private var target = ""
    @State private var action = "PROXY"
    @State private var raw = ""
    @State private var error: String?

    private func submit() {
        let text = change.batch ? raw : "\(kind),\(target.trimmingCharacters(in: .whitespaces)),\(action)"
        guard text.utf8.count <= 128 * 1024 else { error = "規則不得超過 128 KiB。"; return }
        let rows = RuleLine.lines(text, proposed: change.original?.proposed ?? false)
        guard !rows.isEmpty else { error = "請先輸入規則。"; return }
        do {
            _ = try EngineBridge.command(["op":"validate","input":rows.map(\.text).joined(separator: "\n")])
        } catch let failure {
            error = failure.localizedDescription
            return
        }
        error = apply(rows)
        if error == nil { dismiss() }
    }

    var body: some View {
        NavigationStack {
            Form {
                if change.batch {
                    Section {
                        TextEditor(text: $raw).font(.callout.monospaced()).frame(minHeight: 190)
                            .scrollContentBackground(.hidden).accessibilityLabel("分流規則文字")
                        PasteButton(payloadType: String.self) { values in
                            if let value = values.first { raw = value }
                        }.foregroundStyle(ruleBackground)
                    } header: { Text("每行一條，依序填入類型、目標、動作") }
                    footer: { Text("DOMAIN-SUFFIX,example.org,DIRECT\nDOMAIN,ads.example.com,REJECT\nIP-CIDR,192.0.2.0/24,PROXY") }
                    .listRowBackground(ruleSurface)
                } else {
                    Section {
                        Picker("類型", selection: $kind) {
                            ForEach(["DOMAIN", "DOMAIN-SUFFIX", "DOMAIN-KEYWORD", "IP-CIDR", "IP-CIDR6"], id: \.self) {
                                Text(ruleKinds[$0] ?? $0).tag($0)
                            }
                        }
                        TextField(kind == "IP-CIDR6" ? "2001:db8::/32" : kind == "IP-CIDR" ? "192.0.2.0/24" : "example.org",
                                  text: $target).accessibilityLabel("規則目標")
                        Picker("動作", selection: $action) {
                            Text("代理").tag("PROXY")
                            Text("直連").tag("DIRECT")
                            Text("封鎖").tag("REJECT")
                        }.pickerStyle(.segmented)
                    } footer: {
                        Text(kind == "DOMAIN-SUFFIX" ? "同時套用至此網域及所有子網域。" :
                             kind == "DOMAIN-KEYWORD" ? "比對網域中任何位置出現的字串，例如 ads。" :
                             "確認後回到清單，儲存時才會套用變更。")
                    }.listRowBackground(ruleSurface)
                }
                if let error { Text(error).foregroundStyle(.orange).listRowBackground(ruleSurface) }
            }
            .textInputAutocapitalization(.never).autocorrectionDisabled()
            .scrollContentBackground(.hidden).background(ruleBackground)
            .navigationTitle(change.original != nil ? "編輯規則" : change.batch ? "批次加入" : "新增規則")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) { Button("完成", action: submit) }
            }
            .onAppear {
                guard let original = change.original else { return }
                raw = original.text
                let fields = original.parts
                guard !change.batch, fields.count == 3 else { return }
                kind = fields[0].uppercased()
                target = fields[1]
                let verb = fields[2].uppercased()
                action = verb == "BLOCK" ? "REJECT" : verb
            }
        }.preferredColorScheme(.dark).tint(ruleAccent)
    }
}
