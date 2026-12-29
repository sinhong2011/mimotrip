import ActivityKit
import SwiftUI
import WidgetKit

@main
struct MimoWidgets: WidgetBundle {
    var body: some Widget {
        ConnectionWidget()
        ConnectionActivity()
    }
}

private struct ConnectionEntry: TimelineEntry {
    let date: Date
    let status: ConnectionStatus?
    var fresh: Bool { status?.isCurrent(at: date) == true }
    var connected: Bool { fresh && status?.since != nil }
    var title: String {
        guard fresh else { return status == nil ? MLS("開啟 MimoTrip") : MLS("待確認") }
        return connected ? MLS("已連線") : MLS("未連線")
    }
    var symbol: String { fresh ? (connected ? "paperplane.fill" : "pause.fill") : "arrow.clockwise" }
    var tint: Color { connected ? .mint : .violet }
    var traffic: ConnectionStatus.Traffic? { status?.recentTraffic(at: date) }
    var detail: String {
        guard connected else { return fresh ? MLS("點按開啟總覽") : MLS("點按查看最新狀態") }
        let parts = [status?.core?.title, status?.mode?.title].compactMap { $0 }
        return parts.isEmpty ? "VPN" : parts.joined(separator: " · ")
    }
}

private struct StatusProvider: TimelineProvider {
    func placeholder(in context: Context) -> ConnectionEntry {
        ConnectionEntry(date: .now, status: nil)
    }
    func getSnapshot(in context: Context, completion: @escaping (ConnectionEntry) -> Void) {
        completion(ConnectionEntry(date: .now, status: context.isPreview ? .off() : .latest()))
    }
    func getTimeline(in context: Context, completion: @escaping (Timeline<ConnectionEntry>) -> Void) {
        let status = ConnectionStatus.latest()
        let now = Date()
        var entries = [ConnectionEntry(date: now, status: status)]
        // Explicit stale entry even when WidgetKit defers the next reload.
        if let status, status.expiry > now {
            entries.append(ConnectionEntry(date: status.expiry, status: status))
        }
        completion(Timeline(entries: entries, policy: .after(now.addingTimeInterval(900))))
    }
}

private struct ConnectionWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: ConnectionStatus.kind, provider: StatusProvider()) { entry in
            ConnectionFace(entry: entry)
                .containerBackground(for: .widget) {
                    LinearGradient(colors: [Color(red: 0.15, green: 0.14, blue: 0.25), .midnight],
                                   startPoint: .topLeading, endPoint: .bottomTrailing)
                }
                .widgetURL(URL(string: "mimotrip://home"))
        }
        .configurationDisplayName("連線總覽")
        .description("查看 VPN 模式、核心、計時與最近流量，快速開啟節點或匯入。")
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge, .accessoryCircular, .accessoryRectangular, .accessoryInline])
    }
}

private struct ConnectionFace: View {
    let entry: ConnectionEntry
    @Environment(\.widgetFamily) private var family
    @Environment(\.showsWidgetContainerBackground) private var hasBackground
    var body: some View {
        switch family {
        case .accessoryInline:
            Label("MimoTrip · \(entry.title)", systemImage: entry.symbol)
        case .accessoryCircular:
            ZStack {
                AccessoryWidgetBackground()
                Image(systemName: entry.symbol).font(.title3.weight(.semibold))
            }.accessibilityLabel("MimoTrip · \(entry.title)")
        case .accessoryRectangular:
            VStack(alignment: .leading, spacing: 3) {
                Label("MimoTrip · \(entry.title)", systemImage: entry.symbol).font(.headline).minimumScaleFactor(0.72)
                Text(entry.detail).font(.caption).privacySensitive()
                if entry.connected, let start = entry.status?.since {
                    Text(start, style: .timer).font(.caption.bold()).monospacedDigit().privacySensitive()
                }
            }.lineLimit(1).minimumScaleFactor(0.72)
        case .systemMedium, .systemLarge:
            let large = family == .systemLarge
            VStack(spacing: large ? 14 : 7) {
                header
                HStack(alignment: .center, spacing: 12) {
                    VStack(alignment: .leading, spacing: 4) {
                        elapsed
                        Text(entry.detail).font(.caption.bold()).privacySensitive()
                        updated
                    }.frame(maxWidth: .infinity, alignment: .leading)
                    if !large {
                        if let traffic = entry.traffic {
                            VStack(alignment: .leading, spacing: 5) {
                                direction("arrow.down", .mint, traffic.down)
                                direction("arrow.up", .violet, traffic.up)
                            }.frame(maxWidth: .infinity, alignment: .leading).privacySensitive()
                        } else {
                            quiet.frame(maxWidth: .infinity)
                        }
                    }
                }.frame(maxHeight: .infinity)
                if large {
                    if let traffic = entry.traffic {
                        TrafficPair(point: traffic, breakdown: true)
                    } else {
                        quiet.frame(maxWidth: .infinity, maxHeight: .infinity)
                            .background(Color.violet.opacity(0.08), in: RoundedRectangle(cornerRadius: 14))
                    }
                }
                HStack(spacing: 6) {
                    shortcut("nodes", MLS("節點"), "globe")
                    shortcut("add", MLS("匯入"), "plus")
                    shortcut("traffic", MLS("流量"), "chart.bar.fill")
                }.frame(height: large ? 40 : 29)
            }.foregroundStyle(hasBackground ? Color.white : .primary).lineLimit(1).minimumScaleFactor(0.72)
        default:
            VStack(alignment: .leading, spacing: 5) {
                header
                Spacer(minLength: 1)
                elapsed
                Text(entry.detail).font(.caption.bold()).privacySensitive()
                if let traffic = entry.traffic {
                    HStack(spacing: 6) {
                        direction("arrow.down", .mint, traffic.down)
                        direction("arrow.up", .violet, traffic.up)
                    }.privacySensitive()
                }
                updated
            }.foregroundStyle(hasBackground ? Color.white : .primary).lineLimit(1).minimumScaleFactor(0.65)
        }
    }

    private var header: some View {
        HStack(spacing: 5) {
            Image(systemName: entry.symbol).foregroundStyle(entry.tint).widgetAccentable()
            Text("MimoTrip").font(.subheadline.bold())
            Spacer(minLength: 0)
            if entry.connected {
                Text("已連線").font(.caption2.bold()).foregroundStyle(entry.tint)
            }
        }
    }

    private var elapsed: some View {
        Group {
            if entry.connected, let start = entry.status?.since {
                Text(start, style: .timer).monospacedDigit().privacySensitive()
            } else { Text(entry.title) }
        }.font(.system(family == .systemLarge ? .largeTitle : .title3, design: .rounded, weight: .bold))
            .foregroundStyle(entry.tint)
    }

    @ViewBuilder private var updated: some View {
        if let checked = entry.traffic?.sampled ?? entry.status?.checked {
            HStack(spacing: 3) {
                Text(entry.traffic == nil ? MLS("已確認") : MLS("取樣"))
                Text(checked, style: .time)
            }.font(.caption2).foregroundStyle(.secondary)
        }
    }

    private var quiet: some View {
        VStack(spacing: 5) {
            Image(systemName: entry.connected ? "chart.bar" : "shield")
            Text(entry.connected ? MLS("尚無流量取樣") : MLS("沒有近期資料")).font(.caption)
        }.foregroundStyle(.secondary)
    }

    private func direction(_ image: String, _ tint: Color, _ value: UInt64) -> some View {
        HStack(spacing: 3) {
            Image(systemName: image).foregroundStyle(tint)
            Text(TrafficPair.bytes(Double(value))).monospacedDigit()
        }.font(.caption.bold())
    }

    private func shortcut(_ path: String, _ name: String, _ icon: String) -> some View {
        Link(destination: URL(string: "mimotrip://" + path)!) {
            HStack(spacing: 7) {
                Image(systemName: icon).foregroundStyle(Color.violet).frame(width: 18)
                Text(name).font(.caption.bold())
            }.padding(.horizontal, 5).frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(Color.violet.opacity(0.13), in: RoundedRectangle(cornerRadius: 12))
        }
    }
}

private extension Color {
    static let violet = Color(red: 0.72, green: 0.68, blue: 1)
    static let midnight = Color(red: 0.071, green: 0.075, blue: 0.106)
}

private struct TrafficPair: View {
    let point: ConnectionStatus.Traffic
    var breakdown = false

    static func bytes(_ bytes: Double) -> String {
        var amount = bytes
        let units = ["B", "KB", "MB", "GB", "TB", "PB", "EB"]
        var index = 0
        while amount >= 1000, index < units.count - 1 {
            amount /= 1000
            index += 1
        }
        let digits = amount < 100 && index > 0 ? 1 : 0
        return amount.formatted(.number.precision(.fractionLength(0...digits))) + " " + units[index]
    }

    var body: some View {
        VStack(spacing: 8) {
            HStack(spacing: 8) {
                item(MLS("下載"), "arrow.down", .mint, point.down, point.downRate)
                item(MLS("上傳"), "arrow.up", .violet, point.up, point.upRate)
            }
            if breakdown, let share = point.downloadFraction {
                GeometryReader { geometry in
                    HStack(spacing: 0) {
                        Color.mint.frame(width: geometry.size.width * CGFloat(share))
                        Color.violet
                    }.clipShape(Capsule())
                }.frame(height: 7).accessibilityHidden(true)
                HStack {
                    Text("下載佔比")
                    Spacer()
                    Text(share, format: .percent.precision(.fractionLength(0)))
                }.font(.caption.weight(.medium)).foregroundStyle(.secondary)
            }
        }.lineLimit(1).minimumScaleFactor(0.72).privacySensitive()
    }

    private func item(_ title: String, _ icon: String, _ color: Color,
                      _ total: UInt64, _ rate: Double?) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 4) {
                Image(systemName: icon)
                Text(title)
                Spacer(minLength: 0)
                if let rate { Text(Self.bytes(rate) + "/s").monospacedDigit() }
            }.font(.caption2.bold()).foregroundStyle(color)
            Text(Self.bytes(Double(total))).font(breakdown ? .title3.bold() : .subheadline.bold()).monospacedDigit()
        }.padding(.horizontal, 9).padding(.vertical, breakdown ? 12 : 6)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(color.opacity(0.1), in: RoundedRectangle(cornerRadius: 12))
            .accessibilityElement(children: .combine)
    }
}

private struct ConnectionActivity: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: MimoActivity.self) { context in
            VStack(spacing: 10) {
                HStack(spacing: 10) {
                    activityMark(context)
                        .frame(width: 36, height: 36).background(.white.opacity(0.09), in: Circle())
                    VStack(alignment: .leading, spacing: 3) {
                        Text("MimoTrip").font(.headline)
                        Text(detail(context)).font(.caption).foregroundStyle(.white.opacity(0.78)).privacySensitive()
                    }
                    Spacer(minLength: 0)
                    VStack(alignment: .trailing, spacing: 3) {
                        elapsed(context).font(.system(.title3, design: .rounded, weight: .bold))
                        checked(context)
                    }.frame(maxWidth: 118, alignment: .trailing)
                }
                if !context.isStale, let traffic = context.state.traffic {
                    TrafficPair(point: traffic)
                }
            }.padding(15).lineLimit(1).minimumScaleFactor(0.75).foregroundStyle(.white)
                .activityBackgroundTint(Color.midnight)
                .activitySystemActionForegroundColor(.violet)
                .widgetURL(URL(string: "mimotrip://home"))
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    HStack(spacing: 6) { activityMark(context); Text("MimoTrip").font(.headline) }
                }
                DynamicIslandExpandedRegion(.trailing) {
                    elapsed(context).font(.headline)
                }
                DynamicIslandExpandedRegion(.bottom) {
                    VStack(alignment: .leading, spacing: 7) {
                        HStack {
                            Text(detail(context)).font(.subheadline.bold()).privacySensitive()
                            Spacer()
                            checked(context)
                        }
                        if !context.isStale, let traffic = context.state.traffic {
                            TrafficPair(point: traffic)
                        }
                        HStack {
                            Link(destination: URL(string: "mimotrip://nodes")!) {
                                Label("節點", systemImage: "globe")
                            }
                            Spacer()
                            Link(destination: URL(string: "mimotrip://traffic")!) {
                                Label("流量趨勢", systemImage: "chart.bar.fill")
                            }
                        }.font(.caption.weight(.semibold)).foregroundStyle(Color.violet)
                    }.padding(.horizontal, 6).lineLimit(1).minimumScaleFactor(0.75)
                }
            } compactLeading: {
                HStack(spacing: 3) {
                    activityMark(context)
                    if !context.isStale, let mode = context.attributes.mode {
                        Text(mode.title).font(.caption2.bold()).privacySensitive()
                    }
                }
            } compactTrailing: {
                if context.isStale { Image(systemName: "clock.badge.questionmark").foregroundStyle(Color.violet) }
                else { elapsed(context).frame(width: 59).font(.caption2.bold()) }
            } minimal: {
                activityMark(context)
            }
            .widgetURL(URL(string: "mimotrip://home"))
            .keylineTint(Color.violet)
        }
    }
    private func checked(_ context: ActivityViewContext<MimoActivity>) -> some View {
        let traffic = context.isStale ? nil : context.state.traffic
        return HStack(spacing: 3) {
            Text(traffic == nil ? MLS("已確認") : MLS("取樣"))
            Text(traffic?.sampled ?? context.state.checked, style: .time)
        }.font(.caption2).foregroundStyle(.secondary)
    }
    private func detail(_ context: ActivityViewContext<MimoActivity>) -> String {
        if context.isStale { return MLS("狀態待確認 · 點按更新") }
        let parts = [context.attributes.core?.title, context.attributes.mode?.title].compactMap { $0 }
        return parts.isEmpty ? MLS("VPN 已連線") : parts.joined(separator: " · ")
    }
    private func activityMark(_ context: ActivityViewContext<MimoActivity>) -> some View {
        Image(systemName: context.isStale ? "arrow.clockwise" : "paperplane.fill")
            .foregroundStyle(context.isStale ? Color.violet : .mint)
    }
    @ViewBuilder private func elapsed(_ context: ActivityViewContext<MimoActivity>) -> some View {
        if context.isStale { Text("待確認").foregroundStyle(Color.violet) }
        else {
            Text(context.attributes.since, style: .timer).multilineTextAlignment(.trailing)
                .monospacedDigit().lineLimit(1).minimumScaleFactor(0.7).foregroundStyle(.mint).privacySensitive()
        }
    }
}
