import SwiftUI
import AVFoundation
import VisionKit
import Vision

struct ImportScanner: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @Environment(\.scenePhase) private var phase
    @State private var state: CameraPhase = .checking
    @State private var retry = 0
    @State private var processing = false
    @State private var issue: String?
    @State var batch: ConfigFrames? = nil
    var openImporter: (() -> Void)? = nil
    let picked: (String) -> Void

    private enum CameraPhase {
        case checking, ready, denied, unavailable, unsupported
    }

    var body: some View {
        NavigationStack {
            Group {
                if phase != .active || state == .checking {
                    ProgressView().tint(.lavender)
                } else if state == .ready {
                    ZStack {
                        CameraReader(picked: receive) { state = .unavailable }
                            .clipped()
                        Image(systemName: "viewfinder")
                            .resizable().scaledToFit().frame(maxWidth: 330, maxHeight: 330)
                            .padding(32).fontWeight(.ultraLight).foregroundStyle(Color.jade.opacity(0.8))
                            .shadow(color: .black.opacity(0.45), radius: 5)
                            .allowsHitTesting(false).accessibilityHidden(true)
                    }
                    .safeAreaInset(edge: .bottom, spacing: 0) {
                        VStack(alignment: .leading, spacing: 10) {
                            if let batch { ConfigProgress(batch: batch) }
                            else { Label("將一個 QR 碼放進畫面，辨識後再確認匯入。", systemImage: "qrcode.viewfinder") }
                            if let issue { Text(issue).foregroundStyle(.orange) }
                        }.font(.callout.weight(.medium)).padding(20)
                            .frame(maxWidth: .infinity).background(.ultraThinMaterial)
                    }
                } else {
                    ContentUnavailableView {
                        Label(state == .denied ? MLS("相機權限已關閉") : MLS("無法使用相機掃描"), systemImage: "camera.fill")
                    } description: {
                        Text("你仍可返回匯入畫面，選擇相片中的 QR 碼，或直接貼上連結。")
                    } actions: {
                        if state == .denied {
                            Button("開啟設定") {
                                if let settings = URL(string: UIApplication.openSettingsURLString) { openURL(settings) }
                            }.buttonStyle(.bordered)
                        } else if state == .unavailable {
                            Button("再試一次") { retry += 1 }.buttonStyle(.bordered)
                        }
                        Button("返回匯入") { openImporter?(); dismiss() }
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Color.night)
            .navigationTitle("掃描 QR 碼").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() } }
            }
        }
        .task(id: phase == .active ? retry : -1) {
            guard phase == .active else { state = .checking; return }
            #if targetEnvironment(simulator) || MIMO_PREVIEW
            if ProcessInfo.processInfo.arguments.contains("--ui-config-qr") {
                try? await Task.sleep(for: .milliseconds(450))
                let value = await Task.detached(priority: .userInitiated) {
                    try? ImportSource.fixtureConfigQR()
                }.value
                guard !Task.isCancelled else { return }
                if let value { receive(value) } else { state = .unavailable }
                return
            }
            let rules = ProcessInfo.processInfo.arguments.contains("--ui-rule-qr")
            if rules || ProcessInfo.processInfo.arguments.contains("--ui-scan-qr") {
                // Same handoff as the camera delegate. Exercise QR encoding,
                // Vision decoding, sheet dismissal and the real import flow.
                try? await Task.sleep(for: .milliseconds(450))
                guard !Task.isCancelled else { return }
                if let link = ImportSource.fixtureQR(rules: rules) { picked(link) }
                else { state = .unavailable }
                return
            }
            #endif
            guard DataScannerViewController.isSupported else { state = .unsupported; return }
            state = .checking
            if AVCaptureDevice.authorizationStatus(for: .video) == .notDetermined {
                _ = await AVCaptureDevice.requestAccess(for: .video)
            }
            guard !Task.isCancelled else { return }
            switch AVCaptureDevice.authorizationStatus(for: .video) {
            case .authorized: state = DataScannerViewController.isAvailable ? .ready : .unavailable
            case .denied: state = .denied
            default: state = .unsupported
            }
        }
    }

    private func receive(_ text: String) {
        guard !processing else { return }
        processing = true
        guard batch != nil || ConfigFrames.recognizes(text) else { picked(text); return }
        let previous = batch?.frames ?? []
        Task {
            do {
                let next = try await Task.detached(priority: .userInitiated) {
                    try ConfigFrames.collect(text, after: previous)
                }.value
                if next.complete { picked(next.frames.joined(separator: "\n")); return }
                issue = nil
                batch = next
            } catch {
                issue = (error as? EngineBridge.Failure)?.reason ?? MLS("無效的加密設定碼。")
            }
            processing = false
        }
    }
}

private struct CameraReader: UIViewControllerRepresentable {
    let picked: (String) -> Void
    let failed: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(
            recognizedDataTypes: [.barcode(symbologies: [.qr])],
            qualityLevel: .balanced, recognizesMultipleItems: false,
            isHighFrameRateTrackingEnabled: false, isPinchToZoomEnabled: true,
            isGuidanceEnabled: false, isHighlightingEnabled: true
        )
        scanner.delegate = context.coordinator
        DispatchQueue.main.async { [weak scanner, weak coordinator = context.coordinator] in
            guard let scanner, let coordinator, !coordinator.done else { return }
            do { try scanner.startScanning() }
            catch { coordinator.finish(scanner, value: nil) }
        }
        return scanner
    }

    func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {}
    static func dismantleUIViewController(_ scanner: DataScannerViewController, coordinator: Coordinator) {
        coordinator.done = true
        scanner.delegate = nil
        scanner.stopScanning()
    }

    @MainActor final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        private let reader: CameraReader
        private var lastValue: String?
        var done = false
        init(_ reader: CameraReader) { self.reader = reader }

        func finish(_ scanner: DataScannerViewController, value: String?) {
            guard !done else { return }
            done = true
            scanner.stopScanning()
            if let value { reader.picked(value) } else { reader.failed() }
        }

        func dataScanner(_ scanner: DataScannerViewController, didAdd items: [RecognizedItem], allItems: [RecognizedItem]) {
            recognize(scanner, items)
        }
        func dataScanner(_ scanner: DataScannerViewController, didUpdate items: [RecognizedItem], allItems: [RecognizedItem]) {
            recognize(scanner, items)
        }
        func dataScanner(_ scanner: DataScannerViewController, didTapOn item: RecognizedItem) {
            recognize(scanner, [item])
        }
        private func recognize(_ scanner: DataScannerViewController, _ items: [RecognizedItem]) {
            for case .barcode(let barcode) in items {
                guard let value = barcode.payloadStringValue, !value.isEmpty else { continue }
                guard !done, lastValue != value else { return }
                lastValue = value
                reader.picked(value)
                return
            }
        }

        func dataScanner(_ scanner: DataScannerViewController,
                         becameUnavailableWithError error: DataScannerViewController.ScanningUnavailable) {
            finish(scanner, value: nil)
        }
    }
}
