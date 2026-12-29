import SwiftUI

/// The same explicit action stays in reach after import, even on a long node list.
struct KeychainSave: View {
    @EnvironmentObject private var app: Client
    @Environment(\.dynamicTypeSize) private var type
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var confirmingRemoval = false
    var compact = false

    private enum StateLabel: String {
        case unavailable = "鑰匙圈無法使用"
        case empty = "本機鑰匙圈"
        case temporary = "僅限本次使用"
        case edited = "有未儲存的變更"
        case saving = "正在儲存"
        case saved = "已儲存"
        case failed = "儲存失敗"

        var color: Color {
            switch self {
            case .saved: .jade
            case .unavailable, .failed: .orange
            case .empty: .mist
            default: .lavender
            }
        }
        var symbol: String {
            switch self {
            case .saved: "checkmark.shield.fill"
            case .unavailable, .failed: "exclamationmark.triangle.fill"
            default: "key.fill"
            }
        }
    }

    private var state: StateLabel {
        if !app.allowedToSave { return .unavailable }
        if app.saving { return .saving }
        if app.needsSave {
            if app.saveFailed { return .failed }
            return app.saved ? .edited : .temporary
        }
        return app.saved ? .saved : .empty
    }

    private var detail: String {
        switch state {
        case .unavailable: return MLS("請解鎖後重新開啟，原有副本會保留。")
        case .empty: return MLS("加入節點或分流規則後，可儲存在這台裝置。")
        case .failed: return MLS("變更仍在記憶體中，解鎖後可重試。")
        case .saving: return MLS("正在更新本機鑰匙圈。")
        case .saved: return MLS("已保存在這台裝置的鑰匙圈。")
        case .edited where app.removingStoredNodes: return MLS("儲存後，本機副本將不再保留節點。")
        case .edited, .temporary:
            var counts: [String] = []
            if !app.library.nodes.isEmpty { counts.append(MLS("%d 個節點", app.library.nodes.count)) }
            if app.library.url != nil { counts.append(MLS("訂閱")) }
            if app.ruleSummary.count > 0 { counts.append(app.ruleSummary.countLabel) }
            if app.ruleSummary.fallback != .automatic { counts.append(app.ruleSummary.policyLabel) }
            else if app.ruleSummary.count == 0 && !app.library.rules.isEmpty { counts.append(MLS("規則設定")) }
            if counts.isEmpty { counts.append(MLS("代理設定")) }
            return counts.joined(separator: " · ")
        }
    }

    private func save() { Task { await app.save() } }

    private var summary: some View {
        HStack(spacing: 11) {
            Image(systemName: state.symbol)
                .font(.system(size: 17, weight: .semibold))
                .symbolRenderingMode(.hierarchical)
                .contentTransition(.symbolEffect(.replace))
                .foregroundStyle(state.color)
                .frame(width: 38, height: 38)
                .background(state.color.opacity(0.13), in: RoundedRectangle(cornerRadius: 13))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(MLS(state.rawValue))
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(state == .saved || state == .failed ? state.color : .white)
                Text(detail)
                    .font(.caption).foregroundStyle(Color.mist).fixedSize(horizontal: false, vertical: true)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("本機鑰匙圈")
            .accessibilityValue(Text(MLS(state.rawValue)))
            .accessibilityHint(Text(detail))
            .accessibilityIdentifier("keychain.status")
        }.frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private var action: some View {
        if state == .saving {
            ProgressView().tint(.lavender).frame(width: 44, height: 44)
        } else if app.allowedToSave && app.needsSave {
            Button {
                if app.removingStoredNodes { confirmingRemoval = true } else { save() }
            } label: {
                Text(state == .failed ? MLS("重試") : app.saved ? MLS("儲存變更") : MLS("存入鑰匙圈"))
                    .font(.subheadline.weight(.semibold))
                    .padding(.horizontal, 15).frame(minHeight: 44)
                    .background(Color.lavender, in: Capsule()).foregroundStyle(Color.night)
            }
            .buttonStyle(.plain)
            .disabled(!app.canSave).opacity(app.canSave ? 1 : 0.55)
            .accessibilityLabel(state == .failed ? MLS("重試儲存到本機鑰匙圈") : MLS("儲存到本機鑰匙圈"))
            .accessibilityHint("只更新這台裝置的節點、訂閱、規則與設定")
            .accessibilityIdentifier("keychain.save")
            .confirmationDialog("將鑰匙圈的節點清單清空？", isPresented: $confirmingRemoval, titleVisibility: .visible) {
                Button("儲存空白節點清單", role: .destructive, action: save)
                Button("取消", role: .cancel) {}
            } message: { Text("保留目前的分流規則與其他設定，移除先前儲存的節點。") }
        }
    }

    var body: some View {
        let layout = type.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: 12))
            : AnyLayout(HStackLayout(spacing: 10))
        let shape = RoundedRectangle(cornerRadius: compact ? 21 : 24, style: .continuous)
        layout { summary; action }
            .padding(compact ? 12 : 16)
            .background(Color.plate, in: shape)
            .overlay(shape.strokeBorder(state.color.opacity(compact ? 0.28 : 0.15)))
            .animation(reduceMotion ? nil : .easeInOut(duration: 0.2), value: state)
    }
}

private struct KeychainInset: ViewModifier {
    @EnvironmentObject private var app: Client
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let enabled: Bool

    func body(content: Content) -> some View {
        let visible = enabled && (app.needsSave || app.saving || app.receipt != nil)
        content.safeAreaInset(edge: .bottom, spacing: 0) {
            if visible {
                KeychainSave(compact: true)
                    .frame(maxWidth: 640)
                    .shadow(color: .black.opacity(0.2), radius: 12, y: 5)
                    .padding(.horizontal, 14).padding(.vertical, 8)
                    .transition(reduceMotion ? .opacity : .move(edge: .bottom).combined(with: .opacity))
            }
        }.animation(reduceMotion ? nil : .easeOut(duration: 0.21), value: visible)
    }
}

extension View {
    func keychainSaveInset(_ enabled: Bool) -> some View {
        modifier(KeychainInset(enabled: enabled))
    }
}
