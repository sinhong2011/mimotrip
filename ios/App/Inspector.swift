import SwiftUI
import UniformTypeIdentifiers

// Keep only display fields. No request paths, headers, cookies, or payloads
// are retained by the view or sent with the proposed rule.
private struct HARRecord: Identifiable, Sendable {
    let id = UUID()
    let host: String
    let status: Int
    let milliseconds: Double?
    let bytes: Int64?

    var failed: Bool { status == 0 || status >= 400 }

    var domainRule: String? {
        let parts = host.split(separator: ".", omittingEmptySubsequences: false)
        guard host.utf8.count <= 253, parts.count > 1,
              parts.last?.contains(where: { $0.isLetter }) == true else { return nil }
        for label in parts {
            guard (1...63).contains(label.utf8.count), label.first != "-", label.last != "-",
                  label.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") })
            else { return nil }
        }
        return "DOMAIN,\(host),REJECT"
    }
}

private enum HARFailure: String, Error {
    case size = "檔案過大，請選取 8 MiB 以內的 HAR。"
    case count = "一次最多可檢視 10,000 筆請求，請分批匯出。"
    case empty = "這份 HAR 沒有可顯示的 HTTP 或 HTTPS 請求。"
    case invalid = "無法讀取 HAR，請確認檔案包含 log.entries。"
}

private struct HARArchive: Decodable, Sendable {
    static let limit = 8 * 1024 * 1024
    let records: [HARRecord]

    private enum Key: String, CodingKey {
        case log, entries, request, response, url, status, time, bodySize, content, size
    }

    init(from decoder: Decoder) throws {
        let root = try decoder.container(keyedBy: Key.self)
        let log = try root.nestedContainer(keyedBy: Key.self, forKey: .log)
        var entries = try log.nestedUnkeyedContainer(forKey: .entries)
        var rows: [HARRecord] = []
        while !entries.isAtEnd {
            guard entries.currentIndex < 10_000 else { throw HARFailure.count }
            let entry = try entries.nestedContainer(keyedBy: Key.self)
            guard let request = try? entry.nestedContainer(keyedBy: Key.self, forKey: .request),
                  let text = try? request.decode(String.self, forKey: .url),
                  let url = URL(string: text), let scheme = url.scheme?.lowercased(),
                  scheme == "http" || scheme == "https",
                  var host = url.host()?.lowercased(), !host.isEmpty else { continue }
            if host.hasSuffix(".") { host.removeLast() }
            guard !host.isEmpty, host.utf8.count <= 253,
                  !host.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) })
            else { continue }
            let response = try? entry.nestedContainer(keyedBy: Key.self, forKey: .response)
            let code = (try? response?.decode(Int.self, forKey: .status)) ?? 0
            let time = try? entry.decode(Double.self, forKey: .time)
            let body = try? response?.decode(Int64.self, forKey: .bodySize)
            let content = try? response?.nestedContainer(keyedBy: Key.self, forKey: .content)
            let fallback = try? content?.decode(Int64.self, forKey: .size)
            let bytes = [body, fallback].compactMap { $0 }.first { $0 >= 0 }
            rows.append(HARRecord(host: host, status: (100...599).contains(code) ? code : 0,
                                  milliseconds: time.flatMap { $0 >= 0 && $0.isFinite ? $0 : nil },
                                  bytes: bytes))
        }
        guard !rows.isEmpty else { throw HARFailure.empty }
        records = rows
    }

    static func read(_ url: URL) throws -> Data {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        var data = Data()
        while let next = try file.read(upToCount: 128 * 1024), !next.isEmpty {
            guard data.count + next.count <= limit else { throw HARFailure.size }
            data.append(next)
        }
        return data
    }
}

private enum HARFilter: String, CaseIterable {
    case all = "全部"
    case failed = "失敗"
    case slow = "超過 1 秒"

    func matches(_ row: HARRecord) -> Bool {
        switch self {
        case .all: true
        case .failed: row.failed
        case .slow: (row.milliseconds ?? 0) > 1000
        }
    }
}

struct HARInspector: View {
    let draft: (String) -> Void

    @State private var records: [HARRecord] = []
    @State private var picker = false
    @State private var loading = false
    @State private var problem: String?
    @State private var query = ""
    @State private var filter = HARFilter.all

    private let midnight = Color(red: 0x12 / 255.0, green: 0x13 / 255.0, blue: 0x1b / 255.0)
    private let panel = Color(red: 0x1b / 255.0, green: 0x1c / 255.0, blue: 0x26 / 255.0)
    private let lavender = Color(red: 0xb3 / 255.0, green: 0xaa / 255.0, blue: 1)
    private let mint = Color(red: 0x6f / 255.0, green: 0xde / 255.0, blue: 0xc2 / 255.0)

    private func inspect(_ source: @escaping @Sendable () throws -> Data) {
        guard !loading else { return }
        problem = nil
        loading = true
        Task {
            defer { loading = false }
            do {
                let parsed = try await Task.detached(priority: .userInitiated) {
                    let data = try source()
                    guard data.count <= HARArchive.limit else { throw HARFailure.size }
                    return try JSONDecoder().decode(HARArchive.self, from: data)
                }.value
                records = parsed.records
                filter = .all
                query = ""
            } catch {
                problem = MLS(((error as? HARFailure) ?? .invalid).rawValue)
            }
        }
    }

    private var inputs: some View {
        VStack(alignment: .leading, spacing: 12) {
            Label("HAR 請求檢視", systemImage: "doc.text.magnifyingglass")
                .font(.headline)
            Text("選取檔案或貼上 HAR 格式的 JSON。資料只在本機解析，不會上傳。")
                .font(.subheadline).foregroundStyle(.secondary)
            HStack {
                Button { picker = true } label: {
                    Label("選取檔案", systemImage: "folder")
                }
                .buttonStyle(.borderedProminent).foregroundStyle(midnight)
                PasteButton(payloadType: String.self) { values in
                    if let text = values.first {
                        inspect {
                            guard text.utf8.count <= HARArchive.limit else { throw HARFailure.size }
                            return Data(text.utf8)
                        }
                    }
                }
                .foregroundStyle(midnight)
                if loading { ProgressView().controlSize(.small) }
            }
            .disabled(loading)
            if let problem {
                Text(problem).font(.footnote).foregroundStyle(.orange)
            }
        }
        .padding(.vertical, 6)
    }

    private func summary(_ results: [HARRecord]) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text(MLS("%d 筆請求", results.count)).font(.headline)
                Text(MLS("%d 個主機", Set(results.map(\.host)).count)).foregroundStyle(.secondary)
                Spacer()
                Button("清空") {
                    records = []
                    query = ""
                    filter = .all
                    problem = nil
                }
                .buttonStyle(.borderless).disabled(loading)
            }
            .font(.subheadline)
            Picker("請求狀態", selection: $filter) {
                ForEach(HARFilter.allCases, id: \.self) { Text(MLS($0.rawValue)).tag($0) }
            }
            .pickerStyle(.segmented)
            HStack {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                TextField("篩選主機名稱", text: $query)
                    .textInputAutocapitalization(.never).autocorrectionDisabled()
                if !query.isEmpty {
                    Button { query = "" } label: { Image(systemName: "xmark.circle.fill") }
                        .buttonStyle(.borderless).accessibilityLabel("清除搜尋")
                }
            }
            .padding(10).background(midnight, in: RoundedRectangle(cornerRadius: 10))
            Text("點選網域可產生封鎖規則草稿，確認後才會套用。")
                .font(.footnote).foregroundStyle(.secondary)
        }
        .padding(.vertical, 6)
    }

    private func row(_ item: HARRecord) -> some View {
        let rule = item.domainRule
        let code = item.status == 0 ? MLS("失敗") : String(item.status)
        let color = item.failed ? Color.orange : mint
        let duration = item.milliseconds.map { $0.formatted(.number.precision(.fractionLength(0))) + " ms" }
        let size = item.bytes.map { ByteCountFormatter.string(fromByteCount: $0, countStyle: .file) }
        return Button {
            if let rule { draft(rule) }
        } label: {
            HStack(spacing: 12) {
                Text(code).font(.caption.weight(.bold)).monospacedDigit()
                    .foregroundStyle(color).frame(minWidth: 34).padding(6)
                    .background(color.opacity(0.12), in: RoundedRectangle(cornerRadius: 8))
                VStack(alignment: .leading, spacing: 5) {
                    Text(item.host).font(.subheadline.weight(.medium)).foregroundStyle(.white)
                        .lineLimit(2).truncationMode(.middle)
                    HStack(spacing: 12) {
                        Label(duration ?? "—", systemImage: "clock")
                        Label(size ?? "—", systemImage: "arrow.down")
                    }
                    .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
                if rule != nil {
                    Image(systemName: "plus.circle").foregroundStyle(lavender)
                }
            }
            .contentShape(Rectangle())
            .padding(.vertical, 5)
        }
        .buttonStyle(.plain)
        .disabled(rule == nil || loading)
        .accessibilityHint(rule == nil ? MLS("此主機無法建立網域規則") : MLS("建立封鎖此網域的規則草稿"))
    }

    var body: some View {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let visible = records.filter { filter.matches($0) && (term.isEmpty || $0.host.contains(term)) }
        List {
            Section { inputs }.listRowBackground(panel)
            if !records.isEmpty {
                Section { summary(visible) }.listRowBackground(panel)
                Section {
                    if visible.isEmpty {
                        Text("沒有符合條件的請求").foregroundStyle(.secondary)
                    }
                    ForEach(visible) { entry in row(entry) }
                }
                .listRowBackground(panel)
            }
        }
        .scrollContentBackground(.hidden)
        .background(midnight)
        .preferredColorScheme(.dark)
        .tint(lavender)
        .navigationTitle("流量檢視")
        .navigationBarTitleDisplayMode(.inline)
        .fileImporter(isPresented: $picker, allowedContentTypes: [.data]) { result in
            switch result {
            case .success(let url): inspect { try HARArchive.read(url) }
            case .failure: problem = MLS("無法開啟檔案，請重新選取。")
            }
        }
    }
}
