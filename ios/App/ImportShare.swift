import SwiftUI
import CoreImage
import CoreImage.CIFilterBuiltins

struct NodeQRButton: View {
    let node: ProxyNode
    var body: some View { QRAction(item: .node(node)) }
}

struct SubscriptionQRButton: View {
    let url: String
    var body: some View { QRAction(item: .subscription(url)) }
}

struct RuleGroupQRButton: View {
    let group: RuleGroupModel
    let fallback: String
    var body: some View {
        QRAction(item: .rules(.init(group: group, fallback: fallback)))
            .accessibilityIdentifier("rules.group.share")
    }
}

enum QRItem {
    case node(ProxyNode)
    case subscription(String)
    case rules(RuleGroupModel.Shared)

    var title: String {
        switch self {
        case .node: return MLS("節點 QR 碼")
        case .subscription: return MLS("訂閱 QR 碼")
        case .rules: return MLS("規則群組 QR 碼")
        }
    }
    var warning: String {
        switch self {
        case .node: return MLS("這張 QR 碼含有節點位址和連線憑證。任何取得圖片的人都可能使用此節點。")
        case .subscription: return MLS("這張 QR 碼含有完整訂閱網址。任何取得圖片的人都可能下載訂閱裡的所有節點。")
        case .rules: return MLS("QR 碼和分享文字包含群組名稱、網域、IP、比對方式、動作和「其他流量」設定。接收端會預設啟用新群組。")
        }
    }
    var detail: String {
        switch self {
        case .node(let node): return node.name
        case .subscription(let url): return URL(string: url)?.host ?? MLS("HTTPS 訂閱")
        case .rules(let rules): return rules.group.name
        }
    }

    func payload() throws -> Data? {
        switch self {
        case .rules(let rules): return Data(try rules.link().utf8)
        case .subscription(let url):
            guard let address = URL(string: url), address.scheme?.lowercased() == "https",
                  address.host != nil, address.user == nil, address.password == nil else { return nil }
            return Data(url.utf8)
        case .node(let node):
            guard node.link.utf8.count <= 2300 else { return nil }
            // The engine keeps a normalized outbound. Retain its display name in
            // the supported Xray envelope, without including other nodes or rules.
            let raw = Data(node.link.utf8)
            guard node.link.first == "{" else { return raw }
            guard let outbound = try? JSONSerialization.jsonObject(with: raw) as? [String: Any] else { return nil }
            let envelope: [String: Any] = ["remarks": node.name, "outbounds": [outbound]]
            guard let json = try? JSONSerialization.data(withJSONObject: envelope, options: [.withoutEscapingSlashes]) else { return nil }
            // QR byte-mode readers disagree about the default text encoding.
            let ascii = String(decoding: json, as: UTF8.self).utf16.map { unit in
                unit < 128 ? String(UnicodeScalar(UInt8(unit))) : String(format: "\\u%04X", UInt32(unit))
            }.joined()
            return Data(ascii.utf8)
        }
    }

    static func image(_ data: Data) -> CGImage? {
        guard data.count <= 2300 else { return nil }
        let generator = CIFilter.qrCodeGenerator()
        generator.correctionLevel = "M"
        generator.message = data
        guard let output = generator.outputImage else { return nil }
        return CIContext(options: [.cacheIntermediates: false]).createCGImage(output, from: output.extent)
    }
}

private struct QRAction: View {
    let item: QRItem
    @State private var open = false
    var body: some View {
        Button { open = true } label: {
            Image(systemName: "qrcode").font(.title3).foregroundStyle(Color.lavender)
                .frame(width: 44, height: 44)
                .background(Color.lavender.opacity(0.1), in: RoundedRectangle(cornerRadius: 14))
        }
        .accessibilityLabel(MLS("分享%@", item.title))
        .buttonStyle(.plain)
        .sheet(isPresented: $open) {
            QRPresentation(item: item).presentationBackground(Color.night)
        }
    }
}

private struct QRPresentation: View {
    let item: QRItem
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var phase
    @State private var image: CGImage?
    @State private var ruleLink: String?
    @State private var copied = false
    @State private var failure: String?

    private func hide() {
        image = nil
        ruleLink = nil
        copied = false
    }

    private func reveal() {
        do {
            guard let data = try item.payload(), let output = QRItem.image(data) else {
                throw RuleGroupModel.Shared.Failure.invalid
            }
            image = output
            if case .rules = item { ruleLink = String(decoding: data, as: UTF8.self) }
        } catch RuleGroupModel.Shared.Failure.invalidName {
            failure = MLS("分享時請使用 1 至 32 個字元的單行群組名稱，不含網址。")
        } catch {
            if case .rules = item {
                failure = MLS("無法產生規則群組 QR 碼。請縮短清單，分享內容上限為 1,800 位元組。")
            } else {
                failure = MLS("資料過長或無法轉為單一 QR 碼。請改用原始分享連結。")
            }
        }
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 22) {
                    if let image, phase == .active {
                        Image(decorative: image, scale: 1).interpolation(.none).resizable()
                            .scaledToFit().frame(maxWidth: 350)
                            .padding(24).background(.white, in: RoundedRectangle(cornerRadius: 24))
                            .privacySensitive()
                        Text("使用另一台裝置上的 MimoTrip 掃描。QR 碼會在 60 秒後隱藏。")
                            .font(.footnote).foregroundStyle(Color.mist)
                        if let ruleLink {
                            Button {
                                UIPasteboard.general.string = ruleLink
                                copied = true
                            } label: {
                                Label(copied ? MLS("已複製分享文字") : MLS("複製分享文字"),
                                      systemImage: copied ? "checkmark" : "doc.on.doc")
                            }.accessibilityIdentifier("rules.group.copy")
                        }
                        Button(action: hide) {
                            Label("立即隱藏", systemImage: "eye.slash").spotlight()
                        }
                    } else {
                        Image(systemName: "lock.shield.fill")
                            .font(.system(size: 39)).foregroundStyle(Color.lavender)
                            .frame(width: 90, height: 90).background(Color.lavender.opacity(0.12), in: Circle())
                        VStack(spacing: 10) {
                            Text(item.detail).font(.title3.bold()).lineLimit(2).privacySensitive()
                            Text(item.warning).font(.body).lineSpacing(4)
                            Text("只向信任的人展示，請避免截圖或錄影。")
                                .font(.footnote.weight(.semibold)).foregroundStyle(Color.jade)
                        }.panel()
                        if let failure {
                            Text(failure)
                                .foregroundStyle(Color.mist).font(.callout)
                        } else {
                            Button(action: reveal) { Label("了解風險並顯示", systemImage: "qrcode").spotlight() }
                            .disabled(phase != .active)
                        }
                    }
                }.frame(maxWidth: 460).padding(24).frame(maxWidth: .infinity)
            }.background(Color.night)
                .navigationTitle(item.title).navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { Button("關閉") { dismiss() } }
                }
        }
        .onChange(of: phase) { _, next in if next != .active { hide() } }
        .task(id: image != nil) {
            guard image != nil else { return }
            do { try await Task.sleep(for: .seconds(60)) } catch { return }
            hide()
        }
    }
}
