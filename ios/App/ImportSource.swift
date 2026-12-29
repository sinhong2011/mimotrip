import CoreTransferable
import Foundation
import ImageIO
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers
import Vision
import CoreImage
#if targetEnvironment(simulator) || MIMO_PREVIEW
import CoreImage.CIFilterBuiltins
#endif

enum ImportSource {
    static let limit = 2 * 1024 * 1024
    struct Failure: Error { let message: String }

    static func decode(_ image: CGImage) throws -> Set<String> {
        let request = VNDetectBarcodesRequest()
        request.symbologies = [.qr]
        do {
            try VNImageRequestHandler(cgImage: image, options: [:]).perform([request])
            let matches = Set((request.results ?? []).compactMap(\.payloadStringValue))
            if !matches.isEmpty { return matches }
        } catch {
            // A second system decoder works when Vision cannot schedule its request.
        }
        let ctx = CIContext(options: [.useSoftwareRenderer: true, .cacheIntermediates: false])
        let detector = CIDetector(ofType: CIDetectorTypeQRCode, context: ctx,
                                  options: [CIDetectorAccuracy: CIDetectorAccuracyHigh])
        let matches = detector?.features(in: CIImage(cgImage: image)) ?? []
        return Set(matches.compactMap { ($0 as? CIQRCodeFeature)?.messageString })
    }

    #if targetEnvironment(simulator) || MIMO_PREVIEW
    static func fixtureConfigQR() throws -> String {
        var sample = Library()
        sample.url = "https://feed.example.test/list"
        sample.additionalFeeds = [.init(url: "https://other.example.test/list")]
        let link = "vless://00000000-0000-4000-a000-000000000001@demo.example.test:8443?security=tls&encryption=none&type=tcp#Osaka%20Edge"
        sample.nodes = try ProfileParser.parse(link)
        let group = try RuleGroupModel(name: "Examples", action: "PROXY", enabled: true, suffix: true, entries: ["example.org"])
        sample.rules = group.source + "\nDOMAIN,news.example.test,DIRECT\nMATCH,DIRECT"
        sample.mode = .rule
        let transfer = ConfigTransfer(library: sample)
        let frames = try transfer.seal(transfer.all, password: String(repeating: "q", count: 12))
        let context = CIContext(options: [.useSoftwareRenderer: true])
        return try frames.map { frame in
            let qr = CIFilter.qrCodeGenerator()
            qr.message = Data(frame.utf8)
            qr.correctionLevel = "M"
            guard let output = qr.outputImage else { throw InputError.invalid }
            let bounded = output.composited(over: CIImage(color: .white).cropped(to: output.extent.insetBy(dx: -5, dy: -5)))
                .transformed(by: .init(scaleX: 8, y: 8))
            guard let image = context.createCGImage(bounded, from: bounded.extent),
                  let match = try decode(image).first, match == frame else { throw InputError.invalid }
            return match
        }.joined(separator: "\n")
    }

    static func fixtureQR(rules: Bool) -> String? {
        let qr = CIFilter.qrCodeGenerator()
        let link = rules ?
            "mimotrip://rules/v1/eyJuYW1lIjoiQUkiLCJzdWZmaXgiOnRydWUsImFjdGlvbiI6IlBST1hZIiwiZmFsbGJhY2siOiJESVJFQ1QiLCJlbnRyaWVzIjpbImV4YW1wbGUuY29tIl19" :
            "vless://00000000-0000-4000-a000-000000000001@demo.example.test:8443?security=tls&encryption=none&type=tcp#Osaka%20Edge"
        qr.message = Data(link.utf8)
        guard let output = qr.outputImage else { return nil }
        let bounded = output.composited(over: CIImage(color: .white).cropped(to: output.extent.insetBy(dx: -5, dy: -5)))
            .transformed(by: .init(scaleX: 8, y: 8))
        guard let image = CIContext(options: [.useSoftwareRenderer: true]).createCGImage(bounded, from: bounded.extent) else { return nil }
        return try? decode(image).first
    }
    #endif

    // PasteButton supplies only the representations authorized by this tap.
    // A bare URL copied from Safari may not offer a plain-text representation.
    static func readPaste(_ providers: [NSItemProvider]) async throws -> String {
        guard providers.count <= 512 else { throw Failure(message: MLS("一次最多貼上 512 筆。")) }
        var result = ""
        for item in providers {
            let value: String? = await withCheckedContinuation { continuation in
                if item.canLoadObject(ofClass: NSString.self) {
                    _ = item.loadObject(ofClass: NSString.self) { text, _ in
                        continuation.resume(returning: text as? String)
                    }
                } else if item.canLoadObject(ofClass: NSURL.self) {
                    _ = item.loadObject(ofClass: NSURL.self) { url, _ in
                        continuation.resume(returning: (url as? URL)?.absoluteString)
                    }
                } else { continuation.resume(returning: nil) }
            }
            guard let value else { throw Failure(message: MLS("剪貼簿沒有可讀取的連結或文字。")) }
            if !result.isEmpty { result.append("\n") }
            guard value.utf8.count <= limit - result.utf8.count else {
                throw Failure(message: MLS("貼上的資料超過 2 MiB。"))
            }
            result += value
        }
        return result
    }

    static func readFile(_ url: URL) async throws -> String {
        try await Task.detached(priority: .userInitiated) {
            let access = url.startAccessingSecurityScopedResource()
            defer { if access { url.stopAccessingSecurityScopedResource() } }
            let meta = try url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
            guard meta.isRegularFile == true else { throw Failure(message: MLS("請選擇一般文字檔案。")) }
            guard (meta.fileSize ?? 0) <= limit else { throw Failure(message: MLS("檔案超過 2 MiB。")) }
            let handle = try FileHandle(forReadingFrom: url)
            defer { try? handle.close() }
            var data = Data()
            while let part = try handle.read(upToCount: min(65_536, limit + 1 - data.count)), !part.isEmpty {
                data.append(part)
                guard data.count <= limit else { throw Failure(message: MLS("檔案超過 2 MiB。")) }
            }
            guard !data.contains(0), let text = String(data: data, encoding: .utf8) else {
                throw Failure(message: MLS("請選擇 UTF-8 文字、YAML 或 JSON 設定檔。"))
            }
            return text
        }.value
    }

    static func readPhoto(_ item: PhotosPickerItem) async throws -> String {
        guard let result = try await item.loadTransferable(type: QRPhoto.self), !result.values.isEmpty else {
            throw Failure(message: MLS("相片裡找不到 QR 碼，請選擇清晰完整的圖片。"))
        }
        guard result.values.count == 1, let text = result.values.first else {
            throw Failure(message: MLS("相片含有多個 QR 碼。請先裁切，僅保留要匯入的那一個。"))
        }
        return text
    }
}

// Read the picker's temporary file in place. Decode a bounded thumbnail rather
// than creating a full-resolution UIImage or requesting photo-library access.
private struct QRPhoto: Transferable {
    let values: Set<String>
    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .image) { file in
            let options: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: 2048
            ]
            guard let source = CGImageSourceCreateWithURL(file.file as CFURL, nil),
                  let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
                throw ImportSource.Failure(message: MLS("無法解碼相片。"))
            }
            return QRPhoto(values: try ImportSource.decode(image))
        }
    }
}
