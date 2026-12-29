import SwiftUI

enum RuleTool: String, CaseIterable, Identifiable {
    case blacklist, whitelist, tester
    var id: String { rawValue }
    var title: String {
        switch self {
        case .blacklist: return "黑名單"
        case .whitelist: return "白名單"
        case .tester: return "規則測試"
        }
    }
    var subtitle: String {
        switch self {
        case .blacklist: return "封鎖"
        case .whitelist: return "直連或代理"
        case .tester: return "網域與 IP"
        }
    }
    var icon: String {
        switch self {
        case .blacklist: return "minus.circle.fill"
        case .whitelist: return "checkmark.shield.fill"
        case .tester: return "magnifyingglass"
        }
    }
    var color: Color {
        switch self {
        case .blacklist: return .orange
        case .whitelist: return ruleMint
        case .tester: return ruleAccent
        }
    }
}

struct RuleShortcuts: View {
    let choose: (RuleTool) -> Void
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        let layout = size.isAccessibilitySize ? AnyLayout(VStackLayout()) : AnyLayout(HStackLayout())
        layout {
            ForEach(RuleTool.allCases) { tool in
                Button { choose(tool) } label: {
                    VStack(spacing: 6) {
                        Image(systemName: tool.icon).font(.headline).foregroundStyle(tool.color)
                        Text(tool.title).font(.subheadline.bold())
                        Text(tool.subtitle).font(.caption).foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity).padding(.vertical, 12)
                    .background(tool.color.opacity(0.095), in: RoundedRectangle(cornerRadius: 13))
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("rules.\(tool.rawValue)")
            }
        }.padding(.vertical, 5)
    }
}

struct RuleToolSheet: View {
    let tool: RuleTool
    let rules: [String]
    let apply: ([String], Bool) -> String?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Group {
                if tool == .tester {
                    RuleTester(rules: rules)
                } else {
                    DomainImport(blacklist: tool == .blacklist, rules: rules, apply: apply)
                }
            }
            .textInputAutocapitalization(.never).autocorrectionDisabled()
            .scrollDismissesKeyboard(.interactively)
            .scrollContentBackground(.hidden).background(ruleBackground)
            .navigationTitle(tool.title).navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(tool == .tester ? "完成" : "取消") { dismiss() }
                }
            }
        }.preferredColorScheme(.dark).tint(ruleAccent)
    }
}

private struct DomainImport: View {
    let blacklist: Bool
    let rules: [String]
    let apply: ([String], Bool) -> String?
    @Environment(\.dismiss) private var dismiss
    @FocusState private var editing: Bool
    @State private var whiteAction: RuleQuick.Action = .direct
    @State private var suffix = true
    @State private var first = false
    @State private var text = ""
    @State private var batch: RuleQuick.Batch?
    @State private var failure: String?

    private var action: RuleQuick.Action { blacklist ? .reject : whiteAction }

    private func reset() { batch = nil; failure = nil }

    private func preview() {
        editing = false
        reset()
        do { batch = try RuleQuick.batch(text, action: action, suffix: suffix, rules: rules) }
        catch { failure = error.localizedDescription }
    }

    private var settings: some View {
        Section {
            if blacklist {
                Label("封鎖 · REJECT", systemImage: "minus.circle.fill").foregroundStyle(.orange)
            } else {
                Picker("符合時使用", selection: $whiteAction) {
                    Text("直連 · DIRECT").tag(RuleQuick.Action.direct)
                    Text("代理 · PROXY").tag(RuleQuick.Action.proxy)
                }.pickerStyle(.segmented)
            }
            Toggle("包含子網域", isOn: $suffix)
            Picker("加入位置", selection: $first) {
                Text("清單末尾").tag(false)
                Text("清單最前").tag(true)
            }
        } footer: {
            Text("僅適用於規則模式下經過 MimoTrip 的流量。第一條符合的規則優先。"
                 + (first ? "新規則排在現有規則之前。" : "若要讓特定網域優先於較廣的規則，請選清單最前。"))
        }.listRowBackground(ruleSurface)
    }

    private var input: some View {
        Section {
            TextEditor(text: $text).font(.callout.monospaced())
                .frame(minHeight: 116).focused($editing).privacySensitive()
                .accessibilityLabel("網域清單")
                .overlay(alignment: .topLeading) {
                    if text.isEmpty {
                        Text("example.org\nstatic.example.net").font(.callout.monospaced())
                            .foregroundStyle(.tertiary).padding(5).allowsHitTesting(false)
                    }
                }
            HStack {
                PasteButton(payloadType: String.self) { values in
                    guard let value = values.first else { return }
                    guard value.utf8.count <= 128 * 1024 else {
                        batch = nil
                        failure = "每份清單最多 128 KiB。"
                        return
                    }
                    text = value
                }.foregroundStyle(ruleBackground)
                Spacer()
                if let batch {
                    Label("可加入 \(batch.additions.count) 條", systemImage: "arrow.down")
                        .font(.subheadline.weight(.medium)).foregroundStyle(ruleMint)
                } else {
                    Button("檢查清單", action: preview).buttonStyle(.bordered)
                        .disabled(text.isEmpty)
                }
            }
            if let failure { Text(failure).font(.footnote).foregroundStyle(.orange) }
        } header: { Text("每行一個網域，略過空行和 # 註解") }
        .listRowBackground(ruleSurface)
    }

    private func summary(_ result: RuleQuick.Batch) -> some View {
        Section {
            LabeledContent("重複略過", value: "\(result.duplicates)")
            LabeledContent("已有其他動作，保留原規則", value: "\(result.conflicts)")
            if !result.additions.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(result.additions.prefix(3), id: \.self) { line in
                        Text(line).font(.caption.monospaced()).privacySensitive()
                    }
                    if result.additions.count > 3 {
                        Text("另有 \(result.additions.count - 3) 條").font(.caption).foregroundStyle(.secondary)
                    }
                }
                Button {
                    failure = apply(result.additions, first)
                    if failure == nil { dismiss() }
                } label: {
                    Text("加入 \(result.additions.count) 條\(action.label)規則")
                        .frame(maxWidth: .infinity).foregroundStyle(ruleBackground)
                }.buttonStyle(.borderedProminent)
            } else {
                Text("沒有需要新增的規則。").foregroundStyle(.secondary)
            }
        } header: { Text("匯入預覽") }
        footer: { Text("不會覆寫已有的相同條件。若要改變動作，請編輯原規則。回到分流規則頁後，請確認儲存。") }
        .listRowBackground(ruleSurface)
    }

    var body: some View {
        Form {
            settings
            input
            if let batch { summary(batch) }
        }
        .onChange(of: text) { reset() }
        .onChange(of: suffix) { reset() }
        .onChange(of: whiteAction) { reset() }
    }
}

private struct RuleTester: View {
    let rules: [String]
    @FocusState private var editing: Bool
    @State private var target = ""
    @State private var match: RuleQuick.Match?
    @State private var failure: String?

    private func run() {
        editing = false
        failure = nil
        match = nil
        do { match = try RuleQuick.test(target, rules: rules) }
        catch { failure = error.localizedDescription }
    }

    private func result(_ hit: RuleQuick.Match) -> some View {
        let color: Color = hit.action == .reject ? .orange : hit.action == .direct ? ruleMint : ruleAccent
        return Section {
            VStack(alignment: .leading, spacing: 10) {
                Text("\(hit.action.label) · \(hit.action.rawValue)").font(.headline).foregroundStyle(color)
                if let number = hit.number, let line = hit.line {
                    Text("命中第 \(number) 條自訂規則")
                    Text(line).font(.footnote.monospaced()).textSelection(.enabled)
                        .foregroundStyle(.secondary).privacySensitive()
                } else {
                    Text(hit.action == .direct ? "未命中自訂規則，符合區域網路預設規則。" :
                         "未命中自訂規則或區域網路規則，預設走代理。")
                }
            }.padding(.vertical, 5)
        } header: { Text("比對結果") }
        .listRowBackground(ruleSurface)
    }

    var body: some View {
        Form {
            Section {
                TextField("example.org、IPv4 或 IPv6", text: $target)
                    .focused($editing).privacySensitive().submitLabel(.search).onSubmit(run)
                    .onChange(of: target) { match = nil; failure = nil }
                Button(action: run) {
                    Label("測試規則", systemImage: "magnifyingglass")
                        .frame(maxWidth: .infinity).foregroundStyle(ruleBackground)
                }.buttonStyle(.borderedProminent).disabled(target.isEmpty)
                if let failure { Text(failure).font(.footnote).foregroundStyle(.orange) }
            } header: { Text("目的地") }
            footer: {
                Text("依照編輯中的規則模擬，不會連線或查詢 DNS。網域只比對網域規則，IP 只比對網段。實際結果取決於核心辨識的目的地。")
            }.listRowBackground(ruleSurface)
            if let match { result(match) }
        }
    }
}
