import SwiftUI

struct Hero: View {
    @EnvironmentObject var app: Client
    let start: ()->Void
    private var title:String {
        if app.library.mode == .direct { return MLS("直連模式") }
        if app.active && app.library.current == nil { return "MimoTrip VPN" }
        return app.library.current?.name ?? MLS("準備出發")
    }
    var body: some View {
        ZStack(alignment:.leading) {
            MimoLandscape().accessibilityHidden(true)
            LinearGradient(colors:[Color.night.opacity(0.42),.clear],startPoint:.leading,endPoint:.trailing)
            VStack(alignment:.leading,spacing:8) {
                HStack(spacing:7) {
                    Circle().fill(app.connected ? Color.jade : Color.lavender).frame(width:8,height:8)
                    Text(app.headline).font(.caption.bold())
                    if let since = app.since, app.connected {
                        Text(since,style:.timer).font(.caption.monospacedDigit())
                    }
                }
                Text(title).font(.system(.title,design:.rounded,weight:.bold))
                    .lineLimit(1).minimumScaleFactor(0.68).frame(maxWidth:220,alignment:.leading).privacySensitive()
                Text(app.library.mode == .direct ? MLS("不使用遠端代理") : app.library.current.map { "\($0.kind.uppercased()) · \($0.transport.uppercased())" } ?? MLS("加入訂閱或分享連結"))
                    .font(.subheadline).foregroundStyle(Color.white.opacity(0.85))
                Spacer()
                Button(action:start) {
                    Label(app.active ? MLS("中斷連線") : app.library.current == nil && app.library.mode != .direct ? MLS("匯入節點") : MLS("啟動 VPN"),
                          systemImage: app.active || app.library.current != nil || app.library.mode == .direct ? "power" : "plus").spotlight()
                }.disabled(app.active ? !app.canDisconnect : app.busy)
            }.padding(21)
        }
        .frame(height:210)
        .clipShape(.rect(cornerRadius:27))
        .overlay(RoundedRectangle(cornerRadius:27).stroke(.white.opacity(0.08)))
    }
}

private func amount(_ n: Double) -> (String,String) {
    let index = max(0,min(4,Int(log2(max(1,n))/10)))
    let v = n/pow(1024,Double(index))
    return (String(format:v >= 100 || index == 0 ? "%.0f" : "%.1f",v),["B","KB","MB","GB","TB"][index])
}

struct SpeedCard: View {
    @EnvironmentObject var app: Client
    let upload: Bool
    var body: some View {
        let color:Color = upload ? .lavender : .jade
        let data = app.samples.map { upload ? $0.up : $0.down }
        let (n,unit) = amount(data.last ?? 0)
        let (total,suffix) = amount(Double(upload ? app.totals.0 : app.totals.1))
        VStack(alignment:.leading,spacing:7) {
            HStack(spacing:6) {
                Image(systemName:upload ? "arrow.up" : "arrow.down").foregroundStyle(color)
                Text(upload ? MLS("上傳") : MLS("下載"))
            }.font(.subheadline.bold())
            HStack(alignment:.lastTextBaseline,spacing:4) {
                Text(data.isEmpty ? "—" : n).font(.system(.title,design:.rounded,weight:.bold))
                Text("\(unit)/s").font(.caption.bold()).foregroundStyle(Color.mist)
            }.monospacedDigit().minimumScaleFactor(0.75).lineLimit(1)
            Text(!app.metered ? MLS("圖表未開啟") : app.memory.isEmpty ? MLS("等待取樣") : MLS("累計 %@ %@", total, suffix))
                .font(.caption).foregroundStyle(Color.mist)
        }.padding(17).padding(.bottom,37).panel(0)
            .overlay(alignment:.bottom) {
                Canvas { ctx,size in
                    let peak = max(1,data.max() ?? 0)
                    var path = Path()
                    path.move(to:CGPoint(x:0,y:size.height-10))
                    for i in 0..<32 {
                        let j = i+data.count-32
                        let v = j >= 0 ? data[j] : 0
                        path.addLine(to:CGPoint(x:size.width*Double(i)/31,y:size.height-10-(size.height-12)*v/peak))
                    }
                    ctx.stroke(path,with:.color(color),lineWidth:2)
                    path.addLine(to:CGPoint(x:size.width,y:size.height))
                    path.addLine(to:CGPoint(x:0,y:size.height))
                    path.closeSubpath()
                    ctx.fill(path,with:.linearGradient(.init(colors:[color.opacity(0.5),color.opacity(0.04)]),
                                                      startPoint:.zero,endPoint:.init(x:0,y:size.height)))
                }.frame(height:45).accessibilityHidden(true)
            }.clipShape(.rect(cornerRadius:24))
    }
}

struct MiniChart: View {
    @EnvironmentObject var app: Client
    var body: some View {
        VStack(alignment:.leading,spacing:15) {
            HStack {
                Label("雙向流量",systemImage:"waveform").font(.headline)
                Spacer()
                Text("↑  上傳").foregroundStyle(Color.lavender)
                Text("↓  下載").foregroundStyle(Color.jade)
            }.font(.caption.bold())
            Canvas { ctx, size in
                let all = app.samples
                let peak = max(1,all.reduce(0.0) { max($0,$1.up,$1.down) })
                let dx = size.width/32
                let mid = size.height/2
                for i in 0..<32 {
                    let left = (Double(i)+0.14)*dx
                    let width = dx*0.72
                    let track = CGRect(x:left,y:0,width:width,height:size.height)
                    ctx.fill(Path(roundedRect:track,cornerRadius:6),with:.color(.white.opacity(0.06)))
                    let j = i+all.count-32
                    if j < 0 { continue }
                    let tx = all[j].up/peak*(mid-2), rx = all[j].down/peak*(mid-2)
                    ctx.fill(Path(roundedRect:CGRect(x:left,y:mid-tx-1,width:width,height:tx),cornerRadius:4),with:.color(.lavender))
                    ctx.fill(Path(roundedRect:CGRect(x:left,y:mid+1,width:width,height:rx),cornerRadius:4),with:.color(.jade))
                }
            }.frame(height:156).accessibilityLabel("最近 32 次流量取樣")
            HStack { Text(MLS("最近 %d 次取樣", app.samples.count)); Spacer(); Text("現在") }.font(.caption).foregroundStyle(Color.mist)
        }.panel()
    }
}

struct TrafficView: View {
    @EnvironmentObject var app: Client
    var body: some View {
        VStack(alignment:.leading,spacing:6) {
            Toggle("即時流量與記憶體",isOn:$app.metered).font(.headline).tint(Color.lavender)
            Text("VPN 連線時，App 在前景每秒取樣一次，只保留最近 32 筆。")
                .font(.footnote).foregroundStyle(Color.mist)
        }.panel()
        MemoryCard()
        HStack(spacing:12) { SpeedCard(upload:true); SpeedCard(upload:false) }
        MiniChart()
    }
}

private struct MemoryCard: View {
    @EnvironmentObject private var app: Client
    @Environment(\.dynamicTypeSize) private var type

    private func mib(_ bytes: UInt64?) -> String {
        guard let bytes, bytes > 0 else { return "—" }
        return String(format: "%.1f", Double(bytes) / 1_048_576)
    }

    var body: some View {
        let latest = app.memory.last
        let layout = type.isAccessibilitySize ? AnyLayout(VStackLayout(spacing: 16)) : AnyLayout(HStackLayout(spacing: 16))
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Label("記憶體", systemImage: "memorychip").font(.headline)
                Spacer()
                if let core = latest?.core, core != .auto {
                    Label(core.title, systemImage: "cpu").font(.caption.bold())
                        .foregroundStyle(Color.jade).padding(.horizontal, 10).padding(.vertical, 6)
                        .background(Color.jade.opacity(0.1), in: Capsule())
                }
            }
            layout {
                metric(MLS("主程式"), color: .lavender, values: app.memory.map(\.app))
                metric(MLS("VPN 擴充功能"), color: .jade, values: app.memory.map(\.tunnel))
            }
            Divider()
            if let latest {
                if latest.peak > 0 {
                    HStack {
                        Label("VPN 行程峰值", systemImage: "arrow.up.to.line")
                        Spacer()
                        Text("\(mib(latest.peak)) MiB").monospacedDigit().bold().foregroundStyle(Color.jade)
                    }.font(.subheadline)
                }
                Text("兩條曲線各自顯示行程的實體記憶體用量。VPN 用量包含代理核心與通道。")
                    .font(.caption).foregroundStyle(Color.mist)
            } else {
                Text(!app.metered ? MLS("開啟取樣即可查看兩個行程的用量。") :
                     app.connected ? MLS("等待通道回傳記憶體用量…") : MLS("連上 VPN 後會開始取樣。"))
                    .font(.footnote).foregroundStyle(Color.mist)
            }
        }.panel()
    }

    private func metric(_ title: String, color: Color, values: [UInt64]) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Circle().fill(color).frame(width: 7, height: 7)
                Text(title).font(.subheadline.weight(.medium))
            }
            HStack(alignment: .lastTextBaseline, spacing: 4) {
                Text(mib(values.last)).font(.system(.title2, design: .rounded, weight: .bold))
                Text("MiB").font(.caption.bold()).foregroundStyle(Color.mist)
            }.monospacedDigit().lineLimit(1).minimumScaleFactor(0.7)
            Canvas { ctx, size in
                let samples = values.suffix(from: (values.lastIndex(of: 0) ?? -1) + 1)
                guard let low = samples.min(), let high = samples.max() else { return }
                let range = max(Double(high - low), 2_097_152)
                let middle = (Double(high) + Double(low)) / 2
                var path = Path()
                var last = CGPoint.zero
                for (index, value) in samples.enumerated() {
                    let x = 3 + (size.width - 6) * CGFloat(32 - samples.count + index) / 31
                    let y = size.height / 2 - CGFloat((Double(value) - middle) / range) * (size.height - 8)
                    last = CGPoint(x: x, y: y)
                    if index == 0 { path.move(to: last) } else { path.addLine(to: last) }
                }
                ctx.stroke(path, with: .color(color), style: .init(lineWidth: 1.8, lineCap: .round, lineJoin: .round))
                ctx.fill(Path(ellipseIn: CGRect(x: last.x - 3, y: last.y - 3, width: 6, height: 6)), with: .color(color))
            }.frame(height: 32).accessibilityHidden(true)
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}

struct MapContent: View {
    @EnvironmentObject var app: Client
    let cities = [("TW",MLS("台北")),("HK",MLS("香港")),("JP",MLS("東京")),("SG",MLS("新加坡")),("US",MLS("舊金山")),("GB",MLS("倫敦")),
                  ("DE",MLS("法蘭克福")),("AU",MLS("雪梨")),("IN",MLS("孟買")),("CA",MLS("多倫多")),("CN",MLS("上海")),("KR",MLS("首爾"))]
    var body: some View {
        ScrollView {
            VStack(spacing:18) {
                MimoMap(origin:app.origin,endpoint:app.endpoint).aspectRatio(1.58, contentMode:.fit).clipShape(.rect(cornerRadius:23))
                VStack(spacing:10) {
                    city(MLS("起點"),selection:$app.origin,tint:.lavender)
                    Divider()
                    city(MLS("終點"),selection:$app.endpoint,tint:.jade)
                }.panel()
                Text("手動選擇兩個地區查看路線示意。不查詢裝置位置或 IP，不影響目前代理。")
                    .font(.footnote).foregroundStyle(Color.mist)
            }.padding(17)
        }.background(Color.night)
    }
    func city(_ label:String,selection:Binding<String>,tint:Color) -> some View {
        HStack {
            Circle().fill(tint).frame(width:8,height:8)
            Text(label).font(.headline)
            Spacer()
            Picker(label,selection:selection) {
                ForEach(cities,id:\.0) { c in Text("\(c.1) · \(c.0)").tag(c.0) }
            }.tint(tint)
        }
    }
}

private enum VPNPrivacy {
    static let local = MLS("MimoTrip 在裝置上處理封包，記錄連線狀態與流量統計供你查看。開發者不收集、出售或分享你的瀏覽紀錄，也不使用這些資料追蹤你。")
    static let dns = MLS("VPN 將 DNS 設為 Cloudflare（1.1.1.1、1.0.0.1）。解析服務可能看見你查詢的網域。")
    static let proxy = MLS("經代理的流量會送往你選擇的節點。營運者可能看見你的 IP、連線目的地與未加密的內容。請只使用可信任的節點。")
}

struct VPNDisclosure: View {
    @EnvironmentObject private var app: Client
    @State private var remember = false
    let mode: Route
    let start: (Bool) -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                Label(MLS("%@模式", mode.title), systemImage: "shield.lefthalf.filled")
                    .font(.title2.bold()).foregroundStyle(Color.lavender)
                Text("連線會套用至系統允許的流量，可能中斷其他 VPN。")
                VStack(alignment: .leading, spacing: 14) {
                    Text(mode == .direct
                        ? MLS("直連模式不經遠端代理。網路服務商可能看見連線目的地。")
                        : VPNPrivacy.proxy)
                    if mode == .rule {
                        Text(app.ruleSummary.fallback.explanation)
                            .font(.subheadline).foregroundStyle(Color.mist)
                    }
                    Divider()
                    Text(VPNPrivacy.dns)
                }.panel()
                Text(VPNPrivacy.local).font(.subheadline).foregroundStyle(Color.mist)
                Toggle(isOn: $remember) {
                    VStack(alignment: .leading, spacing: 5) {
                        Text(MLS("記住「%@」模式的選擇", mode.title)).font(.subheadline.bold())
                        Text("下次使用此模式時略過本頁，更換節點也適用。可在「工具」重設。iOS 仍可能要求授權。")
                            .font(.caption).foregroundStyle(Color.mist)
                    }
                }
                .tint(.lavender)
                .accessibilityIdentifier("vpn.remember")
                .panel(14)
                Button { start(remember) } label: {
                    Text("了解並連線").font(.headline).frame(maxWidth: .infinity, minHeight: 48)
                }
                .buttonStyle(.borderedProminent).tint(Color.lavender).foregroundStyle(Color.night)
                .disabled(app.locked || mode != app.library.mode)
                .accessibilityIdentifier("vpn.confirm")
            }
            .lineSpacing(3).padding(20)
        }
        .navigationTitle("連線與隱私")
    }
}

struct AboutView:View {
    var body: some View {
        List {
            Section("代理連線") {
                Text("由你手動啟動 VPN。規則模式依序比對已啟用的規則，第一條符合的規則生效。未符合任何規則時，依「其他流量」設定處理。")
                Text(VPNPrivacy.proxy)
                Text(VPNPrivacy.dns)
                Text("僅從本程式啟動時傳遞連線設定。系統設定中的 VPN 項目不保存節點金鑰，請在本程式內重新連線。")
            }
            Section("本機資料") {
                Text(VPNPrivacy.local)
                Text("HAR 摘要只在記憶體中處理。小工具可讀取連線摘要和已啟用的流量統計。手動儲存的節點、訂閱和規則只保存在此裝置解鎖時可用的鑰匙圈。")
            }
            Section("開源授權") {
                ForEach(["MimoGo-NOTICES.txt","RustLite-NOTICE.txt","RustLite-LICENSE","Xray-core-LICENSE"],id:\.self) { name in
                    if let url = Bundle.main.url(forResource:name,withExtension:nil),
                       let text = try? String(contentsOf:url,encoding:.utf8) {
                        NavigationLink(name) { ScrollView { Text(text).font(.caption).padding() }.navigationTitle(name) }
                    }
                }
            }
        }.navigationTitle("隱私與授權")
    }
}
