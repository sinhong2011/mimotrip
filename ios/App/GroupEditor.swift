import SwiftUI

private struct GroupEdit: Identifiable {
    let id: UUID
    let original: SmartGroup?
    init(_ group: SmartGroup? = nil) {
        id = group?.id ?? UUID()
        original = group
    }
}

private func protocolTitle(_ kind: String) -> String {
    switch kind {
    case "shadowsocks": return "Shadowsocks"
    case "hysteria": return "Hysteria2"
    case "trojan": return "Trojan"
    default: return kind.uppercased()
    }
}

struct GroupEditor: View {
    @Environment(\.dismiss) private var dismiss
    @State private var groups: [SmartGroup]
    @State private var selection: UUID?
    @State private var editing: GroupEdit?
    @State private var counts: [UUID: Int] = [:]
    @State private var issue: String?
    private let nodes: [ProxyNode]
    private let save: ([SmartGroup], UUID?) -> Void

    init(groups: [SmartGroup], nodes: [ProxyNode], selectedID: UUID?,
         save: @escaping ([SmartGroup], UUID?) -> Void) {
        _groups = State(initialValue: groups)
        _selection = State(initialValue: groups.contains { $0.id == selectedID } ? selectedID : nil)
        self.nodes = nodes
        self.save = save
    }

    var body: some View {
        NavigationStack {
            List {
                Section {
                    choice(nil, title: MLS("全部節點"), count: nodes.count)
                    ForEach(groups) { group in
                        HStack(spacing: 8) {
                            choice(group.id, title: group.name, count: counts[group.id] ?? 0)
                            Button { editing = GroupEdit(group) } label: {
                                Image(systemName: "pencil").frame(width: 44, height: 44)
                            }.buttonStyle(.borderless).accessibilityLabel(MLS("編輯 %@", group.name))
                        }
                    }
                } header: {
                    Text("顯示範圍")
                } footer: {
                    Text("群組會隨節點清單更新。變更只在按下「套用」後生效，不會替你切換連線。")
                }.listRowBackground(Color.plate)
                Section {
                    Button { editing = GroupEdit() } label: {
                        HStack {
                            Label("新增智慧群組", systemImage: "plus.circle.fill")
                            Spacer()
                            Text("\(groups.count) / \(SmartGroup.limit)")
                                .font(.subheadline.monospacedDigit()).foregroundStyle(Color.mist)
                        }
                    }.disabled(groups.count >= SmartGroup.limit)
                } footer: {
                    if groups.count >= SmartGroup.limit {
                        Text(MLS(SmartGroup.Issue.limit.rawValue))
                    } else if groups.isEmpty {
                        Text("例如用「東京、大阪」篩選日本節點，再排除「維護」。")
                    }
                }.listRowBackground(Color.plate)
                if let issue {
                    Text(issue).foregroundStyle(.orange).listRowBackground(Color.plate)
                }
            }
            .scrollContentBackground(.hidden).background(Color.night)
            .navigationTitle("智慧分組").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("套用") {
                        do {
                            try SmartGroup.validate(groups)
                            save(groups, selection)
                            dismiss()
                        } catch { issue = error.localizedDescription }
                    }
                }
            }
            .onChange(of: groups, initial: true) { _, current in
                var next: [UUID: Int] = [:]
                for group in current {
                    next[group.id] = nodes.lazy.filter(group.matches).count
                }
                counts = next
                issue = nil
            }
            .sheet(item: $editing) { change in
                GroupForm(change: change, groups: groups, nodes: nodes) { updated in
                    if let index = groups.firstIndex(where: { $0.id == change.id }) {
                        if let updated { groups[index] = updated }
                        else {
                            groups.remove(at: index)
                            if selection == change.id { selection = nil }
                        }
                    } else if let updated {
                        groups.append(updated)
                        selection = updated.id
                    }
                }
            }
        }.preferredColorScheme(.dark).tint(Color.lavender)
    }

    private func choice(_ id: UUID?, title: String, count: Int) -> some View {
        Button { selection = id } label: {
            HStack(spacing: 12) {
                Image(systemName: selection == id ? "checkmark.circle.fill" : "circle")
                    .foregroundStyle(selection == id ? Color.jade : Color.mist)
                Text(title).font(.headline).lineLimit(2).privacySensitive()
                Spacer(minLength: 4)
                Text(MLS("%d 個", count)).font(.subheadline.monospacedDigit()).foregroundStyle(Color.mist)
            }.frame(minHeight: 44).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityAddTraits(selection == id ? .isSelected : [])
    }
}

private struct GroupForm: View {
    @Environment(\.dismiss) private var dismiss
    @State private var name: String
    @State private var kind: String
    @State private var scope: SmartGroup.Scope
    @State private var include: String
    @State private var exclude: String
    @State private var deleting = false
    let change: GroupEdit
    let groups: [SmartGroup]
    let nodes: [ProxyNode]
    let stage: (SmartGroup?) -> Void

    init(change: GroupEdit, groups: [SmartGroup], nodes: [ProxyNode],
         stage: @escaping (SmartGroup?) -> Void) {
        let original = change.original
        self.change = change
        self.groups = groups
        self.nodes = nodes
        self.stage = stage
        _name = State(initialValue: original?.name ?? "")
        _kind = State(initialValue: original?.kind ?? "")
        _scope = State(initialValue: original?.scope ?? .all)
        _include = State(initialValue: original?.include.joined(separator: "、") ?? "")
        _exclude = State(initialValue: original?.exclude.joined(separator: "、") ?? "")
    }

    private var proposal: Result<SmartGroup, Error> {
        Result {
            let draft = try SmartGroup(id: change.id, name: name, kind: kind, scope: scope,
                                       include: [include], exclude: [exclude])
            try SmartGroup.validate(groups.filter { $0.id != change.id } + [draft])
            return draft
        }
    }

    var body: some View {
        let result = proposal
        NavigationStack {
            Form {
                Section {
                    TextField("群組名稱", text: $name).privacySensitive().accessibilityIdentifier("group.name")
                    Picker("協定", selection: $kind) {
                        Text("不限").tag("")
                        ForEach(SmartGroup.kinds, id: \.self) { Text(protocolTitle($0)).tag($0) }
                    }
                }.listRowBackground(Color.plate)
                Section {
                    Picker("比對欄位", selection: $scope) {
                        Text("全部欄位").tag(SmartGroup.Scope.all)
                        Text("顯示名稱").tag(SmartGroup.Scope.name)
                        Text("主機").tag(SmartGroup.Scope.host)
                    }.pickerStyle(.segmented)
                    TextField("包含任一關鍵字", text: $include, axis: .vertical)
                        .accessibilityIdentifier("group.include")
                        .lineLimit(1...4).privacySensitive()
                    TextField("排除任一關鍵字", text: $exclude, axis: .vertical)
                        .lineLimit(1...4).privacySensitive()
                } header: {
                    Text("關鍵字")
                } footer: {
                    Text("全部欄位包含名稱、主機和協定。用頓號、逗號或換行分隔，不分大小寫。排除優先，符號只按字面比對。")
                }.listRowBackground(Color.plate)
                Section {
                    switch result {
                    case .success(let group): preview(group)
                    case .failure(let error):
                        Text(error.localizedDescription)
                            .foregroundStyle(name.isEmpty ? Color.mist : Color.orange)
                    }
                } header: {
                    Text("符合的節點")
                } footer: {
                    Text("完成後請回到智慧分組按「套用」。")
                }.listRowBackground(Color.plate)
                if change.original != nil {
                    Section {
                        Button("刪除群組", role: .destructive) { deleting = true }
                    }.listRowBackground(Color.plate)
                }
            }
            .scrollContentBackground(.hidden).background(Color.night)
            .scrollDismissesKeyboard(.interactively)
            .textInputAutocapitalization(.never).autocorrectionDisabled()
            .navigationTitle(change.original == nil ? MLS("新增群組") : MLS("編輯群組"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("完成") {
                        if case .success(let group) = result { stage(group); dismiss() }
                    }.disabled((try? result.get()) == nil)
                }
            }
            .alert("刪除這個群組？", isPresented: $deleting) {
                Button("刪除", role: .destructive) { stage(nil); dismiss() }
                Button("取消", role: .cancel) {}
            } message: {
                Text("原有節點會保留，只有分組條件會移除。")
            }
        }.preferredColorScheme(.dark).tint(Color.lavender)
    }

    @ViewBuilder private func preview(_ group: SmartGroup) -> some View {
        let hits = nodes.filter(group.matches)
        Label(MLS("%d / %d 個節點", hits.count, nodes.count), systemImage: "line.3.horizontal.decrease.circle")
            .font(.headline.monospacedDigit()).foregroundStyle(Color.jade)
        if hits.isEmpty {
            Text("目前沒有符合的節點，仍可保留這個群組。").foregroundStyle(Color.mist)
        } else {
            ForEach(hits.prefix(3)) { node in
                Text(node.name).lineLimit(1).privacySensitive()
            }
        }
    }
}
