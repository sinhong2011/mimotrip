import SwiftUI
import UniformTypeIdentifiers

let ruleBackground = Color(red: 0.071, green: 0.075, blue: 0.106)
let ruleSurface = Color(red: 0.106, green: 0.11, blue: 0.149)
let ruleAccent = Color(red: 0.702, green: 0.667, blue: 1)
let ruleMint = Color(red: 0.435, green: 0.87, blue: 0.761)
private let ruleKinds = ["DOMAIN": MLS("完整網域"), "DOMAIN-KEYWORD":MLS("網域關鍵字"), "DOMAIN-SUFFIX": MLS("網域後綴"), "IP-CIDR": MLS("IPv4 網段"), "IP-CIDR6": MLS("IPv6 網段")]

private enum RuleFilter: String, CaseIterable, Identifiable {
    case all = "", proxy = "PROXY", direct = "DIRECT", reject = "REJECT"
    var id: String { rawValue }
    var title: String {
        switch self {
        case .all: MLS("全部")
        case .proxy: MLS("代理")
        case .direct: MLS("直連")
        case .reject: MLS("封鎖")
        }
    }
    var color: Color {
        switch self {
        case .all: .white
        case .proxy: ruleAccent
        case .direct: ruleMint
        case .reject: Color(red:1,green:0.57,blue:0.55)
        }
    }
    var icon: String {
        switch self {
        case .all: "line.3.horizontal"
        case .proxy: "paperplane.fill"
        case .direct: "arrow.up.right"
        case .reject: "minus.circle.fill"
        }
    }
}

private struct RuleLine: Identifiable {
    let id = UUID()
    let text: String
    let proposed: Bool
    let parts: [String]
    let group: RuleGroupModel?
    var comment: Bool { group == nil && text.hasPrefix("#") }
    var expanded: [String] { group?.rows ?? [text] }
    var isFallback: Bool { group == nil && !comment && kind == "MATCH" && parts.count == 2 }
    init(group:RuleGroupModel) {
        self.group = group
        self.text = group.source
        self.parts = ["GROUP", group.name, group.action]
        self.proposed = false
    }
    var kind: String { parts.first?.uppercased() ?? "" }
    var action: RuleFilter {
        let name = parts.last?.uppercased() ?? ""
        return comment ? .all : (name == "BLOCK" ? .reject : RuleFilter(rawValue:name) ?? .all)
    }
    init(text: String, proposed: Bool = false) {
        self.group = nil
        self.text = text
        self.proposed = proposed
        self.parts = text.components(separatedBy:",").map { $0.trimmingCharacters(in:.whitespaces) }
    }

    static func lines(_ text: String, proposed: Bool = false) -> [Self] {
        RuleEntry.parse(text).map {
            switch $0 {
            case .group(let group): return Self(group: group)
            case .line(let line): return Self(text: line, proposed: proposed)
            }
        }
    }
    var valid: Bool { comment || (try? EngineBridge.command(["op":"validate","input":text])) != nil }
}

private struct RuleChange: Identifiable {
    let id = UUID()
    var original: RuleLine?
    var batch = false
    var group = false
    var incoming: RuleGroupModel.Shared?
}

private struct RuleBook {
    let lines: [RuleLine]
    let fallback: String
    var expanded: [String] { lines.flatMap(\.expanded) }
    var allRules: [String] { expanded + (fallback.isEmpty ? [] : ["MATCH,\(fallback)"]) }
    let source: String
    let numbers: [UUID:Int]
    let counts: [RuleFilter:Int]
    let warning: String?

    init(_ rows: [RuleLine], fallback selected: String = "") {
        var list = rows
        var final = selected
        // Extract only a valid terminal MATCH. Let the engine flag conflicts
        // and unreachable rows rather than silently changing their order.
        if final.isEmpty, let last = list.lastIndex(where:{ !$0.comment && $0.group?.enabled != false }),
           list[last].isFallback, list[last].action != .all {
            final = list.remove(at:last).action.rawValue
        }
        lines = list
        fallback = final
        source = (list.map(\.text) + (final.isEmpty ? [] : ["MATCH,\(final)"])).joined(separator:"\n")
        var index: [UUID:Int] = [:]
        var totals: [RuleFilter:Int] = [:]
        var active = 0
        for item in list where !item.comment && item.group?.enabled != false {
            let count = item.group?.count ?? 1
            index[item.id] = active + 1
            totals[item.action, default:0] += count
            active += count
        }
        numbers = index
        totals[.all] = active
        counts = totals
        if source.utf8.count > 128 * 1024 { warning = MLS("規則總長度超過 128 KiB。") }
        else {
            do {
                _ = try EngineBridge.command(["op":"validate", "input":source])
                warning = nil
            } catch { warning = error.localizedDescription }
        }
    }
}

struct RulesEditor: View {
    @EnvironmentObject private var app: Client
    let initial: String
    let save: (String) -> Void
    @Environment(\.dismiss) private var dismiss
    @Binding private var incoming: RuleGroupModel.Shared?
    @State private var book: RuleBook
    @State private var beforeDelete: RuleBook?
    @State private var change: RuleChange?
    @State private var tool: RuleTool?
    @State private var mode: EditMode = .inactive
    @State private var pickingFile = false
    @State private var reading: URL?
    @State private var preview: RuleFile.Preview?
    @State private var exporting = false
    @State private var document: RuleDocument?
    @State private var fileError: String?
    @State private var query = ""
    @State private var filter = RuleFilter.all
    @State private var discard = false
    @State private var help = false

    init(initial: String, draft: String, incoming: Binding<RuleGroupModel.Shared?>, save: @escaping (String) -> Void) {
        let existing = RuleLine.lines(initial)
        self.initial = RuleBook(existing).source
        self.save = save
        _book = State(initialValue: RuleBook(RuleLine.lines(draft, proposed:true) + existing))
        _incoming = incoming
    }

    private var filtering: Bool { filter != .all || !query.isEmpty }
    private var changed: Bool { book.source != initial }
    private var visible: [RuleLine] {
        guard filtering else { return book.lines }
        return book.lines.filter { line in
            (filter == .all || line.action == filter) &&
            (query.isEmpty || line.text.localizedCaseInsensitiveContains(query) || (line.group?.name.localizedCaseInsensitiveContains(query) == true)
                || (ruleKinds[line.kind]?.localizedCaseInsensitiveContains(query) == true))
        }
    }

    private func clearFilter() { filter = .all; query = "" }

    private func replace(_ result: [RuleLine], fallback:String? = nil) -> String? {
        let next = RuleBook(result, fallback:fallback ?? book.fallback)
        guard next.warning == nil else { return next.warning }
        book = next
        beforeDelete = nil
        clearFilter()
        return nil
    }

    private func remove(_ ids: Set<UUID>) {
        beforeDelete = book
        book = RuleBook(book.lines.filter { !ids.contains($0.id) }, fallback:book.fallback)
    }

    private var actions: some View {
        HStack(spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                TextField("搜尋網域或 IP", text:$query)
                    .autocorrectionDisabled().textInputAutocapitalization(.never)
                    .accessibilityIdentifier("rules.search")
                if !query.isEmpty {
                    Button { query = "" } label: { Image(systemName:"xmark.circle.fill").foregroundStyle(.secondary) }
                        .accessibilityLabel("清除搜尋")
                }
            }.padding(.horizontal,13).frame(minHeight:44)
                .background(ruleSurface, in:RoundedRectangle(cornerRadius:15))
            Menu {
                if !app.locked {
                    Button { change = RuleChange(group:true) } label: { Label("新增規則組",systemImage:"rectangle.stack.badge.plus") }
                    Button { change = RuleChange(batch:true) } label: { Label("批次貼上", systemImage:"doc.on.clipboard") }
                    Button { pickingFile = true } label: { Label("匯入規則檔", systemImage:"square.and.arrow.down") }
                        .accessibilityIdentifier("rules.import")
                }
                Button {
                    do {
                        document = RuleDocument(text:try RuleFile.exportText(book.expanded))
                        exporting = true
                    } catch { fileError = error.localizedDescription }
                } label: { Label("匯出規則檔",systemImage:"square.and.arrow.up") }
                    .disabled(book.numbers.isEmpty).accessibilityIdentifier("rules.export")
                Divider()
                Button { help = true } label: { Label("規則如何生效？",systemImage:"questionmark.circle") }
            } label: {
                Image(systemName:"ellipsis").font(.headline).frame(width:44,height:44)
                    .background(ruleSurface,in:Circle())
            }.accessibilityLabel("更多規則操作").accessibilityIdentifier("rules.more")
            if !app.locked {
                Button { change = RuleChange() } label: {
                    Image(systemName:"plus").font(.title3.weight(.semibold)).foregroundStyle(ruleBackground)
                        .frame(width:44,height:44).background(ruleAccent,in:Circle())
                }.accessibilityLabel("新增規則").accessibilityIdentifier("rules.add")
            }
        }.buttonStyle(.plain).disabled(mode.isEditing)
    }

    private var filters: some View {
        HStack(spacing:4) {
            ForEach(RuleFilter.allCases) { f in
                let active = filter == f
                Button { filter = f } label: {
                    VStack(spacing:6) {
                        Text("\(book.counts[f,default:0])")
                            .font(.system(.title3,design:.rounded,weight:.semibold))
                            .monospacedDigit().foregroundStyle(f.color)
                        Text(f.title).font(.caption.weight(.medium))
                            .foregroundStyle(active ? Color.white : Color.secondary).lineLimit(1).minimumScaleFactor(0.8)
                    }.padding(.vertical,9).frame(maxWidth:.infinity)
                        .background(active ? ruleAccent.opacity(0.14) : .clear, in:RoundedRectangle(cornerRadius:13))
                        .contentShape(Rectangle())
                }.buttonStyle(.plain).accessibilityIdentifier("rules.filter.\(f.rawValue)")
                    .accessibilityAddTraits(active ? .isSelected : [])
            }
        }.padding(4).background(ruleSurface,in:RoundedRectangle(cornerRadius:17))
            .disabled(mode.isEditing)
    }

    private func readFile(_ url: URL) async {
        let current = book.expanded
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

    private func row(_ item: RuleLine) -> some View {
        let valid = book.warning == nil || item.valid
        let editable = valid && !item.comment && item.parts.count == 3
        let tint = item.action.color
        let number = book.numbers[item.id]
        return HStack(spacing:8) {
            Button {
                change = RuleChange(original:item, batch:!editable, group:item.group != nil)
            } label: {
                HStack(spacing:12) {
                    if let group = item.group {
                        Image(systemName:"square.stack.3d.up.fill").foregroundStyle(tint)
                            .frame(width:36,height:36).background(tint.opacity(0.12),in:RoundedRectangle(cornerRadius:12))
                        VStack(alignment:.leading, spacing:5) {
                            Text(verbatim:group.name).font(.headline).lineLimit(1).privacySensitive()
                            HStack(spacing:5) {
                                if let number { Text(verbatim:"#\(number)").monospacedDigit() }
                                Text(MLS("%d 個目標",group.count))
                                Text(item.action.title).foregroundStyle(tint)
                            }.font(.caption).foregroundStyle(Color.mist)
                        }
                        Spacer(minLength:0)
                    } else if editable {
                        Image(systemName:item.kind.hasPrefix("IP-") ? "network" : "globe")
                            .foregroundStyle(Color.mist)
                            .frame(width:36,height:36).background(Color.white.opacity(0.055), in:RoundedRectangle(cornerRadius:12))
                            .accessibilityHidden(true)
                        VStack(alignment:.leading,spacing:5) {
                            Text(verbatim:item.parts[1]).font(.subheadline.weight(.semibold))
                                .lineLimit(2).truncationMode(.middle).privacySensitive()
                            HStack(spacing:6) {
                                if let number { Text(verbatim:"#\(number)").monospacedDigit() }
                                Text(ruleKinds[item.kind] ?? item.kind)
                                if item.proposed { Text("HAR 草稿").foregroundStyle(ruleAccent) }
                            }.font(.caption).foregroundStyle(Color.mist)
                        }
                        Spacer(minLength:0)
                        Label(item.action.title, systemImage:item.action.icon).font(.caption.bold())
                            .labelStyle(.titleAndIcon).foregroundStyle(tint)
                            .lineLimit(1).minimumScaleFactor(0.8).padding(.horizontal,10).padding(.vertical,6)
                            .background(tint.opacity(0.12), in:Capsule())
                    } else {
                        Image(systemName:item.comment ? "text.alignleft" : "exclamationmark.triangle.fill")
                        Text(verbatim:item.text).font(.footnote).lineLimit(3).privacySensitive()
                        Spacer()
                    }
                    if item.group == nil && !mode.isEditing { Image(systemName:"chevron.right").font(.caption2.bold()).foregroundStyle(.tertiary) }
                }.foregroundStyle(valid ? Color.primary : Color.orange)
                    .frame(maxWidth:.infinity, minHeight:36)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if let group = item.group, !mode.isEditing {
                RuleGroupQRButton(group: group, fallback: book.fallback)
                Toggle(MLS("啟用規則組"), isOn:Binding(get:{group.enabled},set:{ enabled in
                    var updated = group
                    updated.enabled = enabled
                    let result = book.lines.map { $0.id == item.id ? RuleLine(group:updated) : $0 }
                    if let error = replace(result) { fileError = error }
                })).labelsHidden().tint(ruleMint).disabled(app.locked).accessibilityIdentifier("rules.group.toggle")
            }
        }
        .padding(.horizontal,14).padding(.vertical,12).frame(minHeight:56)
        .background(ruleSurface, in:RoundedRectangle(cornerRadius:17))
        .disabled(mode.isEditing)
        .swipeActions(edge:.trailing, allowsFullSwipe:false) {
            if !app.locked {
                Button { remove([item.id]) } label: { Label("刪除",systemImage:"trash") }.tint(.red)
                Button { change = RuleChange(original:item,batch:!editable,group:item.group != nil) } label: {
                    Label("編輯",systemImage:"pencil")
                }.tint(.indigo)
            }
        }
    }

    private var orderHeader: some View {
        HStack {
            Text(filtering ? MLS("篩選結果") : MLS("比對順序")).font(.subheadline.bold())
            Spacer()
            if !app.locked && beforeDelete == nil && !filtering && !mode.isEditing {
                Button { change = RuleChange(group:true) } label: {
                    Label("新增規則組",systemImage:"plus").font(.subheadline.weight(.medium))
                }.accessibilityIdentifier("rules.group.add")
            }
            if beforeDelete != nil {
                Button {
                    if let backup = beforeDelete { book = backup }
                    beforeDelete = nil
                } label: { Label("復原",systemImage:"arrow.uturn.backward") }.accessibilityIdentifier("rules.undo")
            }
            if filtering {
                Button("清除篩選") { clearFilter() }
            } else if !app.locked && !book.lines.isEmpty {
                Button(mode.isEditing ? MLS("完成") : MLS("重新排序")) {
                    withAnimation { mode = mode.isEditing ? .inactive : .active }
                }.accessibilityIdentifier("rules.reorder")
            }
        }.frame(minHeight:38).buttonStyle(.borderless).font(.subheadline.weight(.medium))
    }

    private var fallback: some View {
        let selected = RuleFilter(rawValue:book.fallback) ?? .all
        return HStack(spacing:12) {
            Image(systemName:"arrow.turn.down.right").foregroundStyle(ruleAccent)
            VStack(alignment:.leading,spacing:5) {
                Text("其他流量").font(.subheadline.weight(.semibold))
                Text(selected == .all ? MLS("本機與內網直連，其餘流量經代理。") : MLS("適用於所有未命中的連線，包括內網。"))
                    .font(.footnote).foregroundStyle(Color.mist)
            }
            Spacer(minLength:0)
            Menu {
                Picker("其他流量", selection: Binding(get:{book.fallback},set:{ value in
                    fileError = replace(book.lines,fallback:value)
                })) {
                    Text("自動").tag("")
                    ForEach(RuleFilter.allCases.filter{$0 != .all}) { f in Text(f.title).tag(f.rawValue) }
                }
            } label:{
                HStack(spacing:5) {
                    Text(selected == .all ? MLS("自動") : selected.title)
                    Image(systemName:"chevron.up.chevron.down").font(.caption)
                }.foregroundStyle(selected.color).font(.subheadline.bold()).fixedSize().frame(minHeight:44)
            }.buttonStyle(.borderless).disabled(mode.isEditing || app.locked).accessibilityIdentifier("rules.fallback")
        }.padding(.horizontal,14).padding(.vertical,12)
            .background(ruleSurface,in:RoundedRectangle(cornerRadius:17))
    }

    private var ruleList: some View {
        let rows = visible
        return List {
            Group {
                VStack(spacing:13) {
                    actions
                    filters
                    if app.locked {
                        HStack(spacing: 12) {
                            Label("連線期間可檢視、測試及分享規則。", systemImage: "lock")
                                .font(.footnote).foregroundStyle(Color.mist)
                            Spacer()
                            Button("規則測試") { tool = .tester }
                                .buttonStyle(.bordered).accessibilityIdentifier("rules.tester")
                        }
                    } else {
                        RuleShortcuts { tool = $0 }.disabled(mode.isEditing)
                    }
                    if book.lines.contains(where:\.proposed) {
                        Text("HAR 草稿已置頂，儲存後生效。").font(.footnote).foregroundStyle(ruleAccent)
                    }
                    if let warning = book.warning {
                        Label(warning,systemImage:"exclamationmark.triangle.fill").font(.footnote).foregroundStyle(.orange)
                    }
                }.padding(.top,8)
                orderHeader
                if rows.isEmpty {
                    VStack(spacing:9) {
                        Image(systemName:filtering ? "magnifyingglass" : "arrow.triangle.branch")
                            .font(.title2.weight(.medium)).foregroundStyle(ruleAccent)
                        Text(filtering ? MLS("沒有符合的規則") : MLS("尚無自訂規則")).font(.headline)
                        if !app.locked && !filtering {
                            Button("新增第一條規則") { change = RuleChange() }.buttonStyle(.borderless)
                        }
                    }.frame(maxWidth:.infinity).padding(.vertical,25)
                        .background(ruleSurface,in:RoundedRectangle(cornerRadius:18))
                }
                ForEach(rows) { item in row(item).moveDisabled(filtering || app.locked).deleteDisabled(app.locked) }
                    .onDelete { offsets in remove(Set(offsets.map { rows[$0].id })) }
                    .onMove { indices, offset in
                        guard !filtering else { return }
                        var list = book.lines
                        list.move(fromOffsets:indices,toOffset:offset)
                        book = RuleBook(list,fallback:book.fallback)
                        beforeDelete = nil
                    }
                if !filtering { fallback }
            }
            .listRowBackground(Color.clear).listRowSeparator(.hidden)
            .listRowInsets(EdgeInsets(top:4,leading:18,bottom:4,trailing:18))
        }.listStyle(.plain).scrollDismissesKeyboard(.interactively)
    }

    private func connectionPreview(_ edit: RuleChange) -> some View {
        let group = edit.incoming?.group ?? edit.original?.group
        let targets = group?.targets ?? [edit.original?.text ?? ""]
        return NavigationStack {
            List {
                if let group {
                    HStack {
                        VStack(alignment: .leading, spacing: 6) {
                            Text(verbatim: group.name).font(.headline)
                            Text(RuleFilter(rawValue: group.action)?.title ?? group.action)
                            Text(group.suffix ? MLS("包含子網域") : MLS("完整網域")).font(.footnote)
                        }
                        Spacer()
                        RuleGroupQRButton(group: group, fallback: edit.incoming?.fallback ?? book.fallback)
                    }
                }
                if edit.incoming != nil {
                    Label("請先中斷 VPN 再調整規則。", systemImage: "lock").foregroundStyle(Color.mist)
                }
                ForEach(targets.indices, id: \.self) { index in
                    Text(verbatim: targets[index]).textSelection(.enabled)
                }
            }
            .privacySensitive().navigationTitle("分流規則").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("完成") { change = nil } }
            }
        }
    }

    var body: some View {
        ruleList
        .disabled(reading != nil)
        .onChange(of: app.locked) { _, locked in if locked { mode = .inactive } }
        .overlay {
            if reading != nil {
                ProgressView("檢查規則檔…").padding().background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16))
            }
        }
        .environment(\.editMode, $mode)
        .scrollContentBackground(.hidden).background(ruleBackground)
        .preferredColorScheme(.dark).tint(ruleAccent)
        .navigationTitle("分流規則").navigationBarTitleDisplayMode(.inline)
        .interactiveDismissDisabled(changed || reading != nil)
        .toolbar {
            ToolbarItem(placement:.cancellationAction) {
                Button {
                    if changed { discard = true } else { dismiss() }
                } label: { Image(systemName:"xmark") }
                .accessibilityLabel("關閉").disabled(reading != nil)
                .confirmationDialog("捨棄未儲存的規則變更？", isPresented:$discard,titleVisibility:.visible) {
                    Button("捨棄變更",role:.destructive) { dismiss() }
                    Button("繼續編輯",role:.cancel) {}
                }
            }
            ToolbarItem(placement:.confirmationAction) {
                Button {
                    save(book.source)
                    dismiss()
                } label: { Image(systemName:"checkmark").fontWeight(.semibold) }
                .accessibilityLabel("確認儲存").accessibilityIdentifier("rules.save")
                .disabled(app.locked || book.warning != nil || reading != nil || mode.isEditing)
            }
        }
        .alert("規則如何生效？",isPresented:$help) {
            Button("好",role:.cancel) {}
        } message: {
            Text("按清單順序比對，第一條符合的規則優先。儲存會選用規則模式，並於下次連線時套用。要在重新開啟後保留，請存入鑰匙圈。")
        }
        .fileImporter(isPresented: $pickingFile, allowedContentTypes: [.data]) { result in
            do { reading = try result.get() }
            catch { if (error as NSError).code != NSUserCancelledError { fileError = MLS("未能打開規則檔。") } }
        }
        .task(id: reading) {
            if let reading { await readFile(reading) }
        }
        .fileExporter(isPresented: $exporting, document: document, contentType: .plainText,
                      defaultFilename: "MimoTrip-rules.txt") { result in
            document = nil
            if case .failure(let error) = result, (error as NSError).code != NSUserCancelledError {
                fileError = MLS("未能匯出規則檔，請確認儲存位置可寫入。")
            }
        }
        .alert("未能套用規則", isPresented: Binding(get: { fileError != nil }, set: { if !$0 { fileError = nil } })) {
            Button("好", role: .cancel) {}
        } message: { Text(fileError ?? "") }
        .sheet(item: $preview) { plan in
            RuleFileReview(plan: plan) {
                fileError = replace(book.lines + plan.additions.map { RuleLine(text: $0) })
            }
        }
        // Consume the pending group once the rules sheet is on screen. A second
        // sheet presented from the editor's initializer can be lost on iPhone.
        .onChange(of: incoming != nil, initial: true) { _, _ in
            guard let pending = incoming else { return }
            incoming = nil
            change = RuleChange(group: true, incoming: pending)
        }
        .sheet(item: $change) { edit in
            if app.locked {
                connectionPreview(edit)
            } else if edit.group {
                RuleGroupForm(group: edit.incoming?.group ?? edit.original?.group,
                              fallback: edit.incoming?.fallback ?? book.fallback,
                              importing: edit.incoming != nil) { group, final in
                    var result = book.lines
                    if let original = edit.original, let index = result.firstIndex(where:{$0.id == original.id}) {
                        result[index] = RuleLine(group:group)
                    } else {
                        result.append(RuleLine(group:group))
                    }
                    return replace(result, fallback:final)
                }
            } else {
                RuleForm(change: edit) { additions in
                    var result = book.lines
                    if let original = edit.original, let index = result.firstIndex(where: { $0.id == original.id }) {
                        result.replaceSubrange(index...index, with: additions)
                    } else {
                        result.append(contentsOf: additions)
                    }
                    return replace(result)
                }
            }
        }
        .sheet(item: $tool) { selected in
            RuleToolSheet(tool: selected, rules: book.allRules) { additions, first in
                var result = book.lines
                let staged = additions.map { RuleLine(text: $0) }
                result.insert(contentsOf: staged, at: first ? 0 : result.count)
                return replace(result)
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
                    Text(plan.additions.isEmpty ? MLS("規則已存在，不需再次匯入。") :
                         MLS("第一條符合的規則優先。可在下一頁調整順序，按「確認儲存」才會套用。"))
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
                    Button(plan.additions.isEmpty ? MLS("完成") : MLS("取消")) { dismiss() }
                }
                if !plan.additions.isEmpty {
                    ToolbarItem(placement: .confirmationAction) {
                        Button(MLS("加入 %d 條", plan.additions.count)) { append(); dismiss() }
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
        guard text.utf8.count <= 128 * 1024 else { error = MLS("規則不得超過 128 KiB。"); return }
        if !change.batch && target.contains(where: { $0 == "," || $0.isNewline }) {
            error = MLS("單一目標不能包含逗號或換行。")
            return
        }
        let rows = RuleLine.lines(text, proposed: change.original?.proposed ?? false)
        guard !rows.isEmpty else { error = MLS("請先輸入規則。"); return }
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
                                  text: $target).accessibilityLabel("規則目標").accessibilityIdentifier("rules.target")
                        Picker("動作", selection: $action) {
                            Text("代理").tag("PROXY")
                            Text("直連").tag("DIRECT")
                            Text("封鎖").tag("REJECT")
                        }.pickerStyle(.segmented)
                    } footer: {
                        Text(kind == "DOMAIN-SUFFIX" ? MLS("同時套用至此網域及所有子網域。") :
                             kind == "DOMAIN-KEYWORD" ? MLS("比對網域中任何位置出現的字串，例如 ads。") :
                             MLS("確認後回到清單，儲存時才會套用變更。"))
                    }.listRowBackground(ruleSurface)
                }
                if let error { Text(error).foregroundStyle(.orange).listRowBackground(ruleSurface) }
            }
            .textInputAutocapitalization(.never).autocorrectionDisabled()
            .scrollContentBackground(.hidden).background(ruleBackground)
            .navigationTitle(change.original != nil ? MLS("編輯規則") : change.batch ? MLS("批次加入") : MLS("新增規則"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(MLS("取消")) { dismiss() } }
                ToolbarItem(placement: .confirmationAction) { Button(MLS("完成"), action: submit).accessibilityIdentifier("rules.done") }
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
