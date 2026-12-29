import SwiftUI

enum RuleTool: String, CaseIterable, Identifiable {
    case blacklist, whitelist, tester
    var id: String { rawValue }
    var title: String {
        switch self {
        case .blacklist: return MLS("黑名單")
        case .whitelist: return MLS("白名單")
        case .tester: return MLS("規則測試")
        }
    }
    var subtitle: String {
        switch self {
        case .blacklist: return MLS("封鎖")
        case .whitelist: return MLS("直連或代理")
        case .tester: return MLS("網域與 IP")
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
        let stacked = size >= .xxLarge
        let layout = stacked ? AnyLayout(VStackLayout(spacing: 9)) : AnyLayout(HStackLayout(spacing: 9))
        let card = RoundedRectangle(cornerRadius: 17, style: .continuous)
        layout {
            ForEach(RuleTool.allCases) { tool in
                Button { choose(tool) } label: {
                    let content = stacked ? AnyLayout(HStackLayout(spacing: 14)) : AnyLayout(VStackLayout(spacing: 7))
                    content {
                        Image(systemName: tool.icon).font(.title3).foregroundStyle(tool.color)
                            .frame(width: 34, height: 34)
                            .background(tool.color.opacity(0.12), in: Circle())
                        VStack(alignment: stacked ? .leading : .center, spacing: 3) {
                            Text(tool.title).font(.subheadline.bold()).foregroundStyle(.white)
                            Text(tool.subtitle).font(.caption).foregroundStyle(Color.mist)
                        }
                        .multilineTextAlignment(stacked ? .leading : .center)
                        .minimumScaleFactor(stacked ? 1 : 0.85)
                        .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(.horizontal, stacked ? 14 : 3).padding(.vertical, 12)
                    .frame(maxWidth: .infinity, minHeight: stacked ? 64 : 110, alignment: stacked ? .leading : .center)
                    .background(ruleSurface, in: card)
                    .overlay(card.strokeBorder(tool.color.opacity(0.18)))
                    .contentShape(card)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text(tool.title))
                .accessibilityHint(Text(tool.subtitle))
                .accessibilityIdentifier("rules.\(tool.rawValue)")
            }
        }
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
                    Button(tool == .tester ? MLS("完成") : MLS("取消")) { dismiss() }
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
            Toggle(isOn: $suffix) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("包含子網域")
                    Text(verbatim: suffix ? "example.org · api.example.org" : "example.org")
                        .font(.caption.monospaced()).foregroundStyle(Color.mist)
                }
            }
            Picker("加入位置", selection: $first) {
                Text("清單末尾").tag(false)
                Text("清單最前").tag(true)
            }
        } footer: {
            Text(first ? MLS("新規則優先。規則模式會依次檢查，第一條符合的規則生效。")
                       : MLS("原有規則優先。如要讓指定網域優先於涵蓋範圍較廣的規則，請選清單最前。"))
        }.listRowBackground(ruleSurface)
    }

    private var input: some View {
        Section {
            TextEditor(text: $text).font(.callout.monospaced())
                .frame(minHeight: 116, maxHeight: 210).focused($editing).privacySensitive()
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
                        failure = MLS("每份清單最多 128 KiB。")
                        return
                    }
                    text = value
                }.foregroundStyle(ruleBackground)
                Spacer()
                if let batch {
                    Label(MLS("可加入 %d 條", batch.additions.count), systemImage: "checkmark.circle.fill")
                        .font(.subheadline.weight(.medium)).foregroundStyle(ruleMint)
                } else {
                    Button("檢查清單", action: preview).buttonStyle(.borderedProminent).foregroundStyle(ruleBackground)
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
                        Text(MLS("另有 %d 條", result.additions.count - 3)).font(.caption).foregroundStyle(.secondary)
                    }
                }
                Button {
                    failure = apply(result.additions, first)
                    if failure == nil { dismiss() }
                } label: {
                    Text(MLS("加入 %d 條%@規則", result.additions.count, action.label))
                        .fontWeight(.semibold).frame(maxWidth: .infinity, minHeight: 32).foregroundStyle(ruleBackground)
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
                Label {
                    Text(verbatim: "\(hit.action.label) · \(hit.action.rawValue)")
                } icon: {
                    Image(systemName: hit.action == .reject ? "hand.raised.fill" :
                            hit.action == .direct ? "arrow.up.right.circle.fill" : "arrow.triangle.branch")
                }.font(.headline).foregroundStyle(color)
                if let number = hit.number, let line = hit.line {
                    Text(RuleFile.Summary.isFallback(line) ? MLS("未符合任何規則，套用「其他流量」設定。") : MLS("命中第 %d 條自訂規則", number))
                    Text(line).font(.footnote.monospaced()).textSelection(.enabled)
                        .foregroundStyle(.secondary).privacySensitive()
                } else {
                    Text(hit.action == .direct ? MLS("其他流量設為自動，本機及內網直連。") :
                         MLS("其他流量設為自動，非本機及內網的流量走代理。"))
                }
            }.padding(.vertical, 5)
        } header: { Text("比對結果") }
        .listRowBackground(ruleSurface)
    }

    var body: some View {
        Form {
            Section {
                HStack {
                    Image(systemName: "globe").foregroundStyle(ruleAccent).accessibilityHidden(true)
                    TextField("example.org、IPv4 或 IPv6", text: $target)
                        .keyboardType(.URL)
                        .focused($editing).privacySensitive().submitLabel(.search).onSubmit(run)
                        .onChange(of: target) { match = nil; failure = nil }
                    if !target.isEmpty {
                        Button { target = ""; editing = true } label: {
                            Image(systemName: "xmark.circle.fill").foregroundStyle(Color.mist)
                                .frame(width: 44, height: 44)
                        }.buttonStyle(.borderless).accessibilityLabel("清除目的地")
                    }
                }.frame(minHeight: 44)
                Button(action: run) {
                    Label("測試規則", systemImage: "magnifyingglass")
                        .fontWeight(.semibold).frame(maxWidth: .infinity, minHeight: 32).foregroundStyle(ruleBackground)
                }.buttonStyle(.borderedProminent).disabled(target.isEmpty)
                if let failure { Text(failure).font(.footnote).foregroundStyle(.orange) }
            } header: { Text("目的地") }
            footer: {
                Text("離線模擬編輯中的規則，不會查詢 DNS。略過停用的群組，網域只比對網域規則，IP 只比對網段。若都不符合，套用「其他流量」設定。實際結果取決於核心辨識的目的地。")
            }.listRowBackground(ruleSurface)
            if let match { result(match) }
        }
    }
}
