import SwiftUI

private extension RuleGroupModel.Issue {
    var message: String {
        switch self {
        case .missingName: return MLS("請為這個群組命名。")
        case .invalidName: return MLS("群組名稱請用一行，最多 80 個字元。")
        case .invalidAction: return MLS("請選擇代理、直連或封鎖。")
        case .empty: return MLS("請加入至少一個網域、IP 位址或網段。")
        case .tooLarge: return MLS("清單或產生的規則超過 128 KiB，請縮短清單。")
        case .tooMany: return MLS("每個群組最多可加入 4,096 個項目。")
        case let .invalidTarget(line, position):
            return MLS("第 %d 行第 %d 項無效。請填寫純網域、IP 位址或 CIDR 網段，不含通訊協定或連接埠。", line, position)
        }
    }
}

struct RuleGroupForm: View {
    private struct Draft: Equatable {
        var name: String
        var text: String
        var action: String
        var enabled: Bool
        var suffix: Bool
        var fallback: String
    }

    private let initial: Draft
    private let title: String
    private let importing: Bool
    private let apply: (RuleGroupModel, String) -> String?
    @Environment(\.dismiss) private var dismiss
    @State private var draft: Draft
    @State private var preview: RuleGroupModel.Targets?
    @State private var inputMessage: String?
    @State private var failure: String?
    @State private var applying = false
    @State private var confirmDiscard = false
    @FocusState private var writing: Bool

    init(group: RuleGroupModel?, fallback: String, importing: Bool = false,
         apply: @escaping (RuleGroupModel, String) -> String?) {
        let value = Draft(name: group?.name ?? "", text: group?.text ?? "",
                          action: group?.action ?? "PROXY", enabled: group?.enabled ?? true,
                          suffix: group?.suffix ?? true, fallback: fallback)
        self.initial = value
        self.importing = importing
        self.title = importing ? MLS("匯入規則群組") : group != nil ? MLS("編輯規則群組") : MLS("新增規則群組")
        self.apply = apply
        _draft = State(initialValue: value)
    }

    private var fallbackLabel: String {
        switch draft.fallback {
        case "DIRECT": return MLS("直連")
        case "PROXY": return MLS("代理")
        case "REJECT": return MLS("封鎖")
        default: return MLS("自動")
        }
    }

    private var actionColor: Color {
        switch draft.action {
        case "DIRECT": return ruleMint
        case "REJECT": return .orange
        default: return ruleAccent
        }
    }

    private var actionLabel: String {
        switch draft.action {
        case "DIRECT": return MLS("直連")
        case "REJECT": return MLS("封鎖")
        default: return MLS("代理")
        }
    }

    private var options: some View {
        Section {
            HStack(spacing: 12) {
                Image(systemName: "square.stack.3d.up.fill")
                    .foregroundStyle(actionColor).frame(width: 38, height: 38)
                    .background(actionColor.opacity(0.13), in: RoundedRectangle(cornerRadius: 12))
                    .accessibilityHidden(true)
                TextField("群組名稱", text: $draft.name)
                    .font(.headline).privacySensitive().submitLabel(.done)
                    .accessibilityIdentifier("rules.group.name")
                Toggle("啟用群組", isOn: $draft.enabled).labelsHidden().tint(ruleMint)
                    .accessibilityIdentifier("rules.group.enabled")
            }
            Picker("符合時使用", selection: $draft.action) {
                Text("代理").tag("PROXY")
                Text("直連").tag("DIRECT")
                Text("封鎖").tag("REJECT")
            }.pickerStyle(.segmented).accessibilityIdentifier("rules.group.action")
            Toggle(isOn: $draft.suffix) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("包含子網域")
                    Text(verbatim: draft.suffix ? "example.org · api.example.org" : "example.org")
                        .foregroundStyle(Color.mist).font(.caption.monospaced())
                }
            }.accessibilityIdentifier("rules.group.suffix")
        } footer: {
            if !draft.enabled {
                Label("群組已停用。保留清單，暫不比對。", systemImage: "pause.circle.fill")
                    .foregroundStyle(.orange)
            }
        }.listRowBackground(ruleSurface)
    }

    private func append(_ values: [String]) {
        writing = false
        let incoming = values.joined(separator: "\n")
        guard !incoming.isEmpty else { return }
        let separator = draft.text.isEmpty || draft.text.hasSuffix("\n") ? "" : "\n"
        guard draft.text.utf8.count + incoming.utf8.count + separator.utf8.count <= RuleGroupModel.byteLimit else {
            failure = RuleGroupModel.Issue.tooLarge.message
            return
        }
        draft.text += separator + incoming
    }

    private var targets: some View {
        Section {
            TextEditor(text: $draft.text)
                .font(.callout.monospaced()).frame(minHeight: 130, maxHeight: 230)
                .focused($writing).privacySensitive()
                .accessibilityLabel("群組清單").accessibilityIdentifier("rules.group.input")
                .overlay(alignment: .topLeading) {
                    if draft.text.isEmpty {
                        Text(verbatim: "example.org, example.net\n192.0.2.1\n2001:db8::/32")
                            .font(.callout.monospaced()).foregroundStyle(.tertiary)
                            .padding(.horizontal, 5).padding(.vertical, 8)
                            .allowsHitTesting(false).accessibilityHidden(true)
                    }
                }
            HStack {
                PasteButton(payloadType: String.self, onPaste: append)
                    .foregroundStyle(ruleBackground)
                Spacer()
                if !draft.text.isEmpty {
                    Button("清除", role: .destructive) { draft.text = "" }.buttonStyle(.borderless)
                }
            }
            if let inputMessage {
                Label(inputMessage, systemImage: "exclamationmark.circle")
                    .foregroundStyle(.orange).font(.footnote)
            } else if let preview {
                summary(preview)
            }
        } header: {
            Text("網域、IP 位址及網段")
        } footer: {
            Text("用逗號或換行分隔。略過 # 後的註解和重複項目。貼上時會加到清單末尾。")
        }.listRowBackground(ruleSurface)
    }

    private func summary(_ result: RuleGroupModel.Targets) -> some View {
        let networks = result.networks
        return VStack(alignment: .leading, spacing: 9) {
            Label(MLS("%d 個網域 · %d 個 IP 或網段", result.count - networks, networks),
                  systemImage: "checkmark.circle.fill")
                .font(.subheadline.weight(.medium)).foregroundStyle(ruleMint)
            if result.duplicates > 0 {
                Text(MLS("已略過 %d 個重複項目", result.duplicates)).font(.footnote).foregroundStyle(Color.mist)
            }
            ForEach(result.sample, id: \.self) { value in
                HStack(spacing: 8) {
                    Image(systemName: value.contains("/") ? "network" : "globe")
                        .foregroundStyle(Color.mist).accessibilityHidden(true)
                    Text(verbatim: value).font(.caption.monospaced()).privacySensitive()
                    Spacer()
                    Text(draft.enabled ? actionLabel : MLS("已停用"))
                        .foregroundStyle(draft.enabled ? actionColor : Color.mist)
                }.font(.caption).accessibilityElement(children: .combine)
            }
            if result.count > result.sample.count {
                Text(MLS("另有 %d 項", result.count - result.sample.count))
                    .font(.caption).foregroundStyle(Color.mist)
            }
        }.accessibilityIdentifier("rules.group.preview")
    }

    private var unmatched: some View {
        Section {
            Picker("其他流量", selection: $draft.fallback) {
                Text("自動").tag("")
                Text("直連").tag("DIRECT")
                Text("代理").tag("PROXY")
                Text("封鎖").tag("REJECT")
            }.accessibilityIdentifier("rules.group.fallback")
        } header: {
            Text("所有規則共用")
        } footer: {
            if draft.fallback.isEmpty {
                Text("若沒有任何規則符合，區域網路直連，其餘流量走代理。")
            } else {
                Text("套用到所有未符合規則的流量，包含區域網路。停用這個群組不會關閉此設定。")
            }
        }.listRowBackground(ruleSurface)
    }

    private func updatePreview(_ text: String) async {
        preview = nil
        inputMessage = nil
        guard !text.isEmpty else { return }
        do {
            try await Task.sleep(for: .milliseconds(180))
            let parsed = try await Task.detached(priority: .userInitiated) {
                try RuleGroupModel.parse(text)
            }.value
            guard !Task.isCancelled, draft.text == text else { return }
            preview = parsed
        } catch let issue as RuleGroupModel.Issue {
            if !Task.isCancelled && draft.text == text { inputMessage = issue.message }
        } catch { /* A newer edit cancelled this preview. */ }
    }

    private func submit() {
        guard !applying else { return }
        writing = false
        applying = true
        do {
            // Always validate the latest edit, even when a debounced preview is pending.
            let model = try RuleGroupModel(name: draft.name, action: draft.action, enabled: draft.enabled,
                                           suffix: draft.suffix, targets: RuleGroupModel.parse(draft.text))
            if let message = apply(model, draft.fallback) { failure = message }
            else { dismiss(); return }
        } catch let issue as RuleGroupModel.Issue { failure = issue.message }
        catch { failure = error.localizedDescription }
        applying = false
    }

    var body: some View {
        NavigationStack {
            Form {
                if importing {
                    Label(MLS("儲存後會新增群組，並將所有規則共用的「其他流量」設為「%@」。請先確認下方設定。", fallbackLabel),
                          systemImage: "exclamationmark.triangle")
                        .font(.subheadline).foregroundStyle(.orange)
                        .listRowBackground(ruleSurface).accessibilityIdentifier("rules.group.notice")
                }
                options
                targets
                unmatched
            }
            .textInputAutocapitalization(.never).autocorrectionDisabled()
            .scrollDismissesKeyboard(.interactively)
            .scrollContentBackground(.hidden).background(ruleBackground)
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("取消") {
                        if draft == initial { dismiss() }
                        else { confirmDiscard = true }
                    }.confirmationDialog("放棄這次群組變更？", isPresented: $confirmDiscard, titleVisibility: .visible) {
                        Button("放棄變更", role: .destructive) { dismiss() }
                        Button("繼續編輯", role: .cancel) {}
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(importing ? MLS("加入群組") : MLS("套用"), action: submit)
                        .accessibilityIdentifier("rules.group.apply")
                        .disabled(applying || (!importing && draft == initial))
                }
                ToolbarItemGroup(placement: .keyboard) {
                    if writing { Spacer(); Button("完成") { writing = false } }
                }
            }
            .alert("未能套用規則群組", isPresented: Binding(get: { failure != nil }, set: { if !$0 { failure = nil } })) {
                Button("好", role: .cancel) {}
            } message: { Text(failure ?? "") }
            .task(id: draft.text) { await updatePreview(draft.text) }
        }
        .interactiveDismissDisabled(draft != initial)
        .preferredColorScheme(.dark).tint(ruleAccent)
    }
}
