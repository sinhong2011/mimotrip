import SwiftUI
import CoreImage
import UniformTypeIdentifiers
import CoreImage.CIFilterBuiltins

struct NodeQRButton: View {
    let node: ProxyNode
    var labeled = false
    var body: some View { QRAction(item: .node(node), labeled: labeled) }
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
    var containsCredentials: Bool {
        if case .rules = self { return false }
        return true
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
            // The engine emits a share URL only if parsing it gives the same outbound.
            // A lossless JSON export remains useful even when too large for one QR.
            if let response = try? EngineBridge.command(["op":"node_share", "input":node.link, "name":node.name]),
               let link = response["link"] as? String, !link.isEmpty {
                return Data(link.utf8)
            }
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
    var labeled = false
    @State private var open = false
    var body: some View {
        Button { open = true } label: {
            HStack(spacing: 12) {
                Image(systemName: "qrcode").font(.title3).foregroundStyle(Color.lavender)
                    .frame(width: 44, height: 44)
                    .background(Color.lavender.opacity(0.1), in: RoundedRectangle(cornerRadius: 14))
                if labeled {
                    VStack(alignment: .leading, spacing: 3) {
                        Text("分享節點連結或 QR 碼").font(.headline)
                        Text("包含連線憑證，可選擇加密分享。").font(.footnote).foregroundStyle(Color.mist)
                    }
                    Spacer(minLength: 0)
                    Image(systemName: "chevron.right").font(.caption.bold()).foregroundStyle(Color.mist)
                }
            }.contentShape(Rectangle())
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
    @State private var shareText: String?
    @State private var copied = false
    @State private var failure: String?

    private var copyID: String {
        switch item {
        case .rules: return "rules.group.copy"
        case .node: return "node.copy"
        case .subscription: return "subscription.copy"
        }
    }

    private func shareActions(_ text: String) -> some View {
        let json = text.first == "{"
        let copyLabel = json ? MLS("複製節點 JSON") : MLS("複製分享文字")
        let shareLabel = json ? MLS("分享節點 JSON") : MLS("分享連結")
        return VStack(spacing: 10) {
            ShareLink(item: text, preview: SharePreview(Text(item.title), image: Image(systemName: "lock.doc"))) {
                Label(shareLabel, systemImage: "square.and.arrow.up").frame(minHeight: 44)
            }.accessibilityIdentifier("share.send")
            Button {
                UIPasteboard.general.setItems([[UTType.plainText.identifier: text]],
                    options: [.localOnly: true, .expirationDate: Date().addingTimeInterval(120)])
                copied = true
            } label: {
                Label(copied ? MLS("已複製，兩分鐘後到期") : copyLabel,
                      systemImage: copied ? "checkmark" : "doc.on.doc").frame(minHeight: 44)
            }.accessibilityIdentifier(copyID)
        }.buttonStyle(.bordered)
    }

    private func hide() {
        image = nil
        shareText = nil
        copied = false
    }

    private func reveal() {
        do {
            guard phase == .active, let data = try item.payload(), !data.isEmpty else {
                throw RuleGroupModel.Shared.Failure.invalid
            }
            image = QRItem.image(data)
            shareText = String(decoding: data, as: UTF8.self)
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
                    if let shareText, phase == .active {
                        if let image {
                            Image(decorative: image, scale: 1).interpolation(.none).resizable()
                                .scaledToFit().frame(maxWidth: 350)
                                .padding(24).background(.white, in: RoundedRectangle(cornerRadius: 24))
                                .privacySensitive()
                            Text("使用另一台裝置上的 MimoTrip 掃描。QR 碼會在 60 秒後隱藏。")
                                .font(.footnote).foregroundStyle(Color.mist)
                        } else {
                            Text("資料超過單一 QR 碼容量，可複製或分享文字。")
                                .font(.footnote).foregroundStyle(Color.mist)
                        }
                        shareActions(shareText)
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
                            if item.containsCredentials {
                                Text("分享連結和 QR 碼未經加密，只向信任的人分享。")
                                    .font(.footnote.weight(.semibold)).foregroundStyle(Color.orange)
                            }
                            Text("只向信任的人展示，請避免截圖或錄影。")
                                .font(.footnote.weight(.semibold)).foregroundStyle(Color.jade)
                        }.panel()
                        if let failure {
                            Text(failure)
                                .foregroundStyle(Color.mist).font(.callout)
                        } else {
                            if case .node(let node) = item {
                                NavigationLink { ConfigExport(node: node) } label: {
                                    Label("加密分享設定", systemImage: "lock.shield").spotlight()
                                }.accessibilityIdentifier("node.encrypt")
                            }
                            Button(action: reveal) { Label("了解風險並顯示", systemImage: "qrcode").frame(minHeight: 44) }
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
        .task(id: shareText != nil) {
            guard shareText != nil else { return }
            do { try await Task.sleep(for: .seconds(60)) } catch { return }
            hide()
        }
    }
}
