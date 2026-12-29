import Foundation

/// Only portable rules cross the file boundary. The Rust engine owns comparison,
/// validation, conflict handling and the order of newly appended rules.
enum RuleFile {
    static let limit = 128 * 1024

    struct Preview: Identifiable, Sendable {
        let id = UUID()
        let name: String
        let existingCount: Int
        let additions: [String]
        let duplicates: Int
    }

    private struct Failure: LocalizedError {
        let errorDescription: String?
        init(_ message: String) { errorDescription = message }
    }

    private static func active(_ text: String) -> [String] {
        text.drop(while: { $0 == "\u{feff}" }).split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty && !$0.hasPrefix("#") }
    }

    /// A display summary, never an input to the engine. Disabled groups and their
    /// headers are comments. MATCH selects the final policy and isn't a condition.
    struct Summary: Equatable {
        enum Fallback: Equatable {
            case automatic, direct, proxy, block, invalid

            var title: String {
                switch self {
                case .automatic: return MLS("自動")
                case .direct: return MLS("直連")
                case .proxy: return MLS("代理")
                case .block: return MLS("封鎖")
                case .invalid: return MLS("請檢查規則")
                }
            }

            var explanation: String {
                switch self {
                case .automatic: return MLS("未符合任何規則時，本機及內網直連，其餘流量走代理。")
                case .direct: return MLS("未符合任何規則的流量全部直連，包括本機及內網。")
                case .proxy: return MLS("未符合任何規則的流量全部走代理，包括本機及內網。")
                case .block: return MLS("未符合任何規則的流量全部封鎖，包括本機及內網。")
                case .invalid: return MLS("請檢查「其他流量」設定。MATCH 只能出現一次，且必須放在最後。")
                }
            }
        }

        let count: Int
        let fallback: Fallback

        static func isFallback(_ line: String) -> Bool {
            line.prefix { $0 != "," }.trimmingCharacters(in: .whitespaces).uppercased() == "MATCH"
        }

        init(_ text: String) {
            var conditions = 0
            var policy: Fallback = .automatic
            for line in RuleFile.active(text) {
                if policy != .automatic { policy = .invalid }
                if !Self.isFallback(line) { conditions += 1; continue }
                guard policy == .automatic else { continue }
                let parts = line.split(separator: ",", omittingEmptySubsequences: false)
                let target = parts.count == 2 ? parts[1].trimmingCharacters(in: .whitespaces).uppercased() : ""
                switch target {
                case "DIRECT": policy = .direct
                case "PROXY": policy = .proxy
                case "BLOCK", "REJECT": policy = .block
                default: policy = .invalid
                }
            }
            count = conditions
            fallback = policy
        }

        var countLabel: String { count == 1 ? MLS("已啟用 1 條規則") : MLS("已啟用 %d 條規則", count) }
        var policyLabel: String { MLS("其他流量 · %@", fallback.title) }
        var detail: String { countLabel + "  ·  " + MLS("其他流量 %@", fallback.title) }
    }

    private static func result(_ command: EngineBridge.Object) throws -> String {
        guard let text = try EngineBridge.command(command)["rules"] as? String else {
            throw Failure(MLS("無法讀取核心傳回的規則。"))
        }
        guard text.utf8.count <= limit else { throw Failure(MLS("合併後的規則超過 128 KiB。")) }
        return text
    }

    static func exportText(_ rules: [String]) throws -> String {
        try result(["op": "shared_rules", "input": rules.joined(separator: "\n")])
    }

    static func preview(_ url: URL, rules: [String]) throws -> Preview {
        guard url.isFileURL, ["txt", "list", "csv"].contains(url.pathExtension.lowercased()) else {
            throw Failure(MLS("請選擇 UTF-8 格式的 .txt、.list 或 .csv 規則檔。"))
        }
        let access = url.startAccessingSecurityScopedResource()
        defer { if access { url.stopAccessingSecurityScopedResource() } }
        let meta = try url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
        guard meta.isRegularFile == true else { throw Failure(MLS("請選擇一般文字檔案。")) }
        let tooLarge = Failure(MLS("規則檔不得超過 128 KiB。"))
        guard (meta.fileSize ?? 0) <= limit else { throw tooLarge }
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        // A provider may omit the size or update the file after the metadata check.
        var data = Data()
        while let chunk = try file.read(upToCount: min(65536, limit + 1 - data.count)), !chunk.isEmpty {
            data.append(chunk)
            guard data.count <= limit else { throw tooLarge }
        }
        guard !data.contains(0), let text = String(data: data, encoding: .utf8) else {
            throw Failure(MLS("請選擇 UTF-8 文字檔。"))
        }
        let incoming = active(text)
        guard !incoming.isEmpty else { throw Failure(MLS("檔案中沒有分流規則。")) }
        if incoming.allSatisfy({ !$0.contains(",") }) {
            throw Failure(MLS("每行需包含類型、目標及動作。若只有網域，請將文字貼到白名單或黑名單。"))
        }
        let existing = rules.joined(separator: "\n")
        let merged = try result(["op": "merge_rules", "existing": existing, "input": text])
        let previous = active(existing)
        let updated = active(merged)
        guard updated.starts(with: previous), updated.count <= previous.count + incoming.count else {
            throw Failure(MLS("合併結果與原有規則不符，已停止匯入。"))
        }
        let additions = Array(updated.dropFirst(previous.count))
        return Preview(name: url.lastPathComponent, existingCount: previous.count,
                       additions: additions, duplicates: incoming.count - additions.count)
    }
}
