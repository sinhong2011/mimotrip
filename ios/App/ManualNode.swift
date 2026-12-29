import SwiftUI

struct ManualNode: View {
    @EnvironmentObject private var app: Client
    @Environment(\.dismiss) private var dismiss
    @State private var form: ManualNodeForm
    @State private var issue: String?
    private let review: (ManualNodeForm, ImportDraft) -> Void

    init(initial: ManualNodeForm, review: @escaping (ManualNodeForm, ImportDraft) -> Void) {
        _form = State(initialValue: initial)
        self.review = review
    }

    var body: some View {
        NavigationStack {
            Form {
                endpoint
                security
                if !form.transports.isEmpty { transport }
                if app.locked {
                    Text("請先中斷 VPN，並等待目前的操作完成。").foregroundStyle(.orange)
                        .listRowBackground(Color.plate)
                }
            }
            .scrollContentBackground(.hidden).background(Color.night)
            .scrollDismissesKeyboard(.interactively)
            .textInputAutocapitalization(.never).autocorrectionDisabled()
            .navigationTitle("手動新增節點").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("預覽", action: preview)
                        .accessibilityIdentifier("manual.preview").disabled(app.locked)
                }
            }
            .alert("無法預覽節點", isPresented: Binding(get: { issue != nil }, set: { if !$0 { issue = nil } })) {
                Button("知道了", role: .cancel) {}
            } message: { Text(issue ?? "") }
        }
        .interactiveDismissDisabled(!form.credential.isEmpty)
        .preferredColorScheme(.dark).tint(Color.lavender)
    }

    private var endpoint: some View {
        Section {
            Picker(selection: $form.kind) {
                ForEach(ManualNodeForm.Kind.allCases, id: \.self) { kind in
                    Text(kind.label).tag(kind)
                }
            } label: {
                Label("協定", systemImage: "network")
            }.accessibilityIdentifier("manual.kind")
            field(MLS("名稱"), MLS("選填，預設使用主機名稱"), $form.name, "name", keyboard: .default)
            field(MLS("伺服器"), MLS("主機名稱或 IP"), $form.host, "host")
            field(MLS("連接埠"), "1–65535", $form.port, "port", keyboard: .numberPad)
            LabeledContent(form.kind.usesID ? MLS("使用者 ID") : MLS("密碼")) {
                SecureField(form.kind.usesID ? MLS("輸入或貼上 UUID") : MLS("輸入或貼上密碼"), text: $form.credential)
                    .textContentType(.none).multilineTextAlignment(.trailing)
                    .accessibilityIdentifier("manual.credential").privacySensitive()
            }
            if form.kind == .shadowsocks {
                Picker("加密方式", selection: $form.method) {
                    ForEach(["aes-128-gcm","aes-256-gcm","chacha20-ietf-poly1305"], id: \.self) { Text($0) }
                }
            }
        } footer: {
            Text("只在本機檢查設定。切換協定時會清除認證資料和進階欄位。")
        }.listRowBackground(Color.plate)
    }

    @ViewBuilder private var security: some View {
        if form.kind != .shadowsocks {
            Section {
                if form.kind.usesID {
                    Picker("安全層", selection: $form.security) {
                        Text("無").tag("none")
                        Text("TLS").tag("tls")
                        if form.kind == .vless { Text("REALITY").tag("reality") }
                    }.pickerStyle(.segmented)
                } else {
                    LabeledContent("安全層", value: "TLS")
                }
                if form.security == "none" {
                    Label("此設定未啟用 TLS 或 REALITY。請確認伺服器要求。", systemImage: "exclamationmark.triangle")
                        .font(.footnote).foregroundStyle(.orange)
                } else {
                    option("SNI", form.security == "reality" ? MLS("必填，伺服器名稱") : MLS("選填，伺服器名稱"), "sni")
                    if form.security == "reality" {
                        option(MLS("公鑰"), MLS("伺服器公鑰"), "pbk")
                        option("Short ID", MLS("選填，十六進位"), "sid")
                        option("SpiderX", MLS("預設 /"), "spx")
                    } else {
                        option("ALPN", MLS("選填，例如 h2,http/1.1"), "alpn")
                    }
                    if form.kind != .hysteria2 {
                        option(MLS("指紋"), MLS("選填，例如 chrome"), "fp")
                    }
                }
            } header: {
                Label("連線安全", systemImage: "lock.shield")
            }.listRowBackground(Color.plate)
        }
    }

    private var transport: some View {
        Section {
            Picker("傳輸方式", selection: $form.transport) {
                ForEach(form.transports, id: \.self) { value in
                    Text(value == "ws" ? "WebSocket" : value.uppercased()).tag(value)
                }
            }
            if form.canUseVision {
                Toggle("XTLS Vision", isOn: $form.vision).tint(Color.jade)
            }
            if form.transport == "grpc" {
                option(MLS("服務名稱"), MLS("gRPC 服務名稱"), "serviceName")
                option("Authority", MLS("選填"), "authority")
            } else if form.transport != "tcp" {
                option("Host", MLS("選填，HTTP 主機名稱"), "httpHost")
                option(MLS("路徑"), MLS("預設 /"), "path")
            }
        } header: {
            Label("傳輸", systemImage: "arrow.left.arrow.right")
        }.listRowBackground(Color.plate)
    }

    private func option(_ title: String, _ hint: String, _ key: String) -> some View {
        field(title, hint, Binding(get: { form.options[key] ?? "" }, set: { form.options[key] = $0 }), key)
    }

    private func field(_ title: String, _ hint: String, _ text: Binding<String>, _ key: String,
                       keyboard: UIKeyboardType = .asciiCapable) -> some View {
        LabeledContent(title) {
            TextField(hint, text: text).keyboardType(keyboard).multilineTextAlignment(.trailing)
                .privacySensitive().accessibilityIdentifier("manual." + key)
        }
    }

    private func preview() {
        guard !app.locked else { return }
        do {
            let node = try ProfileParser.create(form)
            let draft = try ImportDraft(prior: app.library, incoming: [node], source: nil, details: nil, manual: true)
            review(form, draft)
        } catch let failure as EngineBridge.Failure {
            issue = failure.reason
        } catch InputError.duplicate {
            issue = MLS("清單中已有相同連線設定的節點。若要更名，請從節點詳情編輯。")
        } catch InputError.tooMany {
            issue = MLS("清單已滿，請先移除不再使用的節點。")
        } catch {
            issue = MLS("請檢查節點欄位後再試。")
        }
    }
}
