import SwiftUI

private func pigment(_ value: Int) -> Color {
    Color(.sRGB, red: Double(value >> 16 & 255) / 255,
          green: Double(value >> 8 & 255) / 255, blue: Double(value & 255) / 255)
}

private func disc(_ center: CGPoint, _ radius: CGFloat) -> Path {
    Path(ellipseIn: CGRect(x: center.x - radius, y: center.y - radius,
                           width: 2 * radius, height: 2 * radius))
}

private extension GraphicsContext {
    mutating func polygon(_ points: [CGPoint], _ shade: Shading) {
        var shape = Path()
        shape.addLines(points)
        shape.closeSubpath()
        fill(shape, with: shade)
    }

    mutating func light(at center: CGPoint, radius: CGFloat, color: Color) {
        let ramp = Gradient(colors: [color, color.opacity(0)])
        fill(disc(center, radius), with: .radialGradient(ramp, center: center,
                                                        startRadius: 0, endRadius: radius))
    }
}

/// A static illustration with a dark left margin for the connection controls.
struct MimoLandscape: View {
    var body: some View {
        Canvas { context, size in
            guard size.width > 0, size.height > 0 else { return }
            let w = size.width, h = size.height
            let unit = min(w / 365, h / 198)
            let sky = Path(CGRect(origin: .zero, size: size))
            let horizon = CGPoint(x: w * 0.79, y: h * 0.57)
            let night = pigment(0x212044)
            let colors = [pigment(0x39367e), pigment(0xb580d4), pigment(0xffad9b)]
            context.fill(sky, with: .linearGradient(Gradient(colors: colors),
                startPoint: .zero, endPoint: CGPoint(x: 0, y: h * 0.73)))
            context.light(at: horizon, radius: 135 * unit, color: pigment(0xff916e))

            // Repeatable star positions so layout changes never cause flicker.
            for i in 0..<48 {
                let x = w * (0.32 + CGFloat((i * 913 + 59) % 197) / 290)
                let y = h * (0.025 + CGFloat((i * i * 193 + i * 71 + 19) % 103) / 228)
                let point = CGPoint(x: x, y: y)
                let white = Color.white.opacity(0.34 + Double(i % 5) * 0.12)
                context.fill(disc(point, i % 4 == 0 ? 0.94 : 0.52), with: .color(white))
                if i % 11 == 0 {
                    context.polygon([CGPoint(x: x, y: y - 3.6), CGPoint(x: x + 0.9, y: y),
                                     CGPoint(x: x, y: y + 3.6), CGPoint(x: x - 0.9, y: y)],
                                    .color(white))
                    context.fill(Path(CGRect(x: x - 2.6, y: y - 0.3, width: 5.2, height: 0.6)),
                                 with: .color(white))
                }
            }
            let sun = CGPoint(x: w * 0.78, y: h * 0.44)
            context.light(at: sun, radius: 71 * unit, color: pigment(0xffce9a).opacity(0.88))
            context.fill(disc(sun, 28 * unit), with: .color(pigment(0xffdfae)))
            for i in 0..<9 {
                let x = w * (0.55 + CGFloat((i * 7) % 13) / 31)
                let y = sun.y + CGFloat(3 + i * 3) * unit
                let rect = CGRect(x: x, y: y, width: CGFloat(24 + i % 3 * 12) * unit, height: unit)
                context.fill(Path(rect), with: .color(.white.opacity(0.25)))
            }

            func ridge(_ heights: [CGFloat], _ top: Int, _ base: Int) {
                var edge = [CGPoint(x: 0, y: h)]
                for (i, height) in heights.enumerated() {
                    let x = w * CGFloat(i) / CGFloat(heights.count - 1)
                    edge.append(CGPoint(x: x, y: h * height / 100))
                }
                edge.append(CGPoint(x: w, y: h))
                let gradient = Gradient(colors: [pigment(top), pigment(base)])
                let start = CGPoint(x: 0, y: h * (heights.min() ?? 0) / 100)
                context.polygon(edge, .linearGradient(gradient, startPoint: start, endPoint: edge[0]))
            }

            func summit(_ x: CGFloat, _ y: CGFloat, _ radius: CGFloat, _ ice: Int, _ face: Int, _ side: Int) {
                func point(_ dx: CGFloat, _ dy: CGFloat) -> CGPoint {
                    CGPoint(x: x * w + radius * unit * dx, y: y * h + radius * unit * dy)
                }
                let peak = point(0, 0), left = point(-1.48, 1), right = point(1.5, 1)
                let split = point(-0.25, 0.53)
                context.polygon([left, peak, right], .color(pigment(face)))
                context.polygon([peak, split, point(0.24, 1), right], .color(pigment(side)))
                context.polygon([peak, point(-0.64, 0.53), left, point(-0.26, 0.36),
                                 point(-0.4, 0.68), split], .color(pigment(ice)))
                context.polygon([peak, point(0.13, 0.36), point(0.37, 0.34)], .color(pigment(face)))
            }

            ridge([71, 63, 66, 60, 52, 58, 49, 56, 38, 50, 46, 55, 41], 0xc58cc5, 0x614d9e)
            summit(0.68, 0.45, 77, 0xffc3b7, 0x9d7fc5, 0x7359aa)
            summit(0.96, 0.36, 85, 0xf5c0c5, 0x9673bd, 0x654e9c)
            summit(0.57, 0.40, 90, 0xe3c2fa, 0x8f7bda, 0x514597)
            summit(0.87, 0.53, 68, 0xffc9cb, 0x8470c6, 0x4b428e)
            ridge([72, 60, 66, 56, 66, 60, 67, 58, 61, 68, 63, 72, 77, 68, 61, 52], 0x6153a4, 0x372f71)
            ridge([77, 72, 78, 70, 67, 75, 62, 68, 74, 71, 78, 83, 81, 73, 69, 62], 0x3f377f, 0x25234e)
            let foot: [CGFloat] = [82, 74, 79, 83, 77, 74, 81, 87, 91, 88, 81, 73]
            ridge(foot, 0x272550, 0x191a3e)
            var trees = Path()
            for i in 0..<48 {
                let t = 0.41 + CGFloat((i * 37) % 49) * 0.59 / 49
                let j = t * CGFloat(foot.count - 1)
                let k = Int(j)
                let base = foot[k] + (foot[k + 1] - foot[k]) * (j - CGFloat(k))
                let y = h * base / 100 + 2
                let height = CGFloat(6 + i * 11 % 16) * unit
                let half = height * 0.21
                trees.move(to: CGPoint(x: t * w - half, y: y))
                trees.addLine(to: CGPoint(x: t * w, y: y - height))
                trees.addLine(to: CGPoint(x: t * w + half, y: y))
                trees.closeSubpath()
            }
            context.fill(trees, with: .color(pigment(0x24224d)))

            var trail = Path()
            trail.move(to: CGPoint(x: w * 0.32, y: h * 0.58))
            trail.addCurve(to: CGPoint(x: w * 0.68, y: h * 0.22),
                           control1: CGPoint(x: w * 0.46, y: -h * 0.07),
                           control2: CGPoint(x: w * 0.55, y: h * 0.45))
            context.stroke(trail, with: .color(.white.opacity(0.72)),
                           style: StrokeStyle(lineWidth: 1.25, lineCap: .round, dash: [3, 5]))
            let mask = Gradient(colors: [night, night.opacity(0.95), night.opacity(0.62), night.opacity(0)])
            context.fill(sky, with: .linearGradient(mask, startPoint: .zero,
                                                    endPoint: CGPoint(x: w * 0.66, y: 0)))
            func plane(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
                CGPoint(x: w * 0.68 + x * unit, y: h * 0.22 + (y - 15) * unit)
            }
            let tip = plane(32, 0), fold = plane(11, 16), tail = plane(12, 26), mid = plane(15, 18)
            context.polygon([plane(0, 12), tip, fold], .color(pigment(0xf2efff)))
            context.polygon([fold, tip, tail], .color(pigment(0x7871eb)))
            context.polygon([tail, mid, plane(20, 19)], .color(pigment(0x524bc9)))
            context.polygon([mid, tip, plane(24, 28)], .color(pigment(0xb9b0ff)))
        }
        .accessibilityHidden(true)
        .allowsHitTesting(false)
    }
}

/// Schematic route between manually chosen locations. No location services.
struct MimoMap: View {
    let origin: String
    let endpoint: String

    private static let places: [String: CGPoint] = [
        "TW": point(121.5, 25), "HK": point(114.2, 22.3), "JP": point(139.7, 35.7),
        "SG": point(103.8, 1.3), "US": point(-122.4, 37.8), "GB": point(-0.1, 51.5),
        "DE": point(8.7, 50.1), "AU": point(151.2, -33.9), "IN": point(72.9, 19.1),
        "CA": point(-79.4, 43.7), "CN": point(121.5, 31.2), "KR": point(127, 37.6)
    ]

    private static func point(_ lon: CGFloat, _ lat: CGFloat) -> CGPoint {
        let projection = 1 - 0.000019 * lat * lat
        return CGPoint(x: 172.5 + lon * 0.91 * projection, y: 118 - lat * 1.14)
    }

    // Half-open longitude runs on the same 3° grid as desktop/map.blood.
    // Construct one shared vector path, without 1,751 individual views.
    private static let land: Path = {
        let rows: [[Int]] = [
            [31, 37, 43, 53],
            [27, 28, 29, 35, 38, 55, 65, 67, 92, 94],
            [20, 24, 27, 28, 39, 54, 65, 66, 79, 80, 92, 95],
            [19, 25, 27, 29, 30, 33, 41, 54, 76, 78, 89, 98],
            [8, 11, 19, 20, 22, 25, 27, 30, 32, 34, 35, 37, 42, 53, 67, 71, 82, 84, 85, 113],
            [6, 19, 21, 23, 24, 26, 27, 31, 34, 38, 42, 49, 64, 73, 75, 120],
            [5, 30, 33, 34, 36, 39, 42, 48, 52, 55, 63, 72, 74, 120],
            [5, 29, 34, 36, 43, 46, 62, 66, 68, 117],
            [6, 8, 14, 29, 33, 39, 58, 59, 62, 63, 64, 65, 68, 107, 112, 114],
            [5, 6, 15, 31, 33, 40, 58, 59, 63, 65, 67, 106, 112, 114],
            [16, 41, 57, 60, 62, 75, 76, 106, 107, 108, 112, 113],
            [17, 38, 40, 42, 60, 108],
            [19, 30, 33, 40, 59, 76, 77, 106, 107, 108],
            [19, 32, 33, 37, 59, 62, 63, 70, 72, 76, 78, 105, 107, 108],
            [19, 36, 57, 60, 64, 69, 73, 76, 77, 103, 106, 107],
            [19, 35, 57, 59, 66, 68, 69, 76, 77, 100, 102, 103, 106, 107],
            [20, 34, 58, 63, 72, 100, 103, 106],
            [21, 33, 57, 64, 66, 68, 71, 101, 102, 104],
            [21, 22, 23, 28, 32, 33, 57, 72, 73, 79, 81, 82, 84, 100],
            [22, 23, 24, 28, 56, 79, 80, 99],
            [24, 27, 32, 33, 55, 72, 73, 80, 83, 98, 100, 101],
            [25, 28, 30, 31, 34, 36, 55, 72, 73, 79, 84, 88, 91, 95],
            [27, 31, 54, 73, 74, 78, 84, 87, 92, 96, 100, 101],
            [30, 32, 55, 76, 84, 87, 93, 96],
            [31, 33, 35, 39, 55, 77, 85, 87, 95, 96, 101, 102],
            [33, 41, 56, 77, 85, 88, 93, 95, 100, 102],
            [34, 43, 62, 76, 92, 94, 98, 100, 101, 102],
            [34, 43, 63, 75, 92, 95, 96, 99],
            [33, 45, 63, 74, 93, 95, 96, 99, 100, 101, 103, 104],
            [33, 48, 63, 74, 94, 95, 100, 101, 105, 108],
            [33, 49, 64, 73, 96, 99, 101, 102, 106, 110],
            [34, 48, 64, 73, 101, 102],
            [35, 48, 64, 73, 103, 105, 107, 109],
            [35, 47, 64, 73, 75, 77, 101, 106, 107, 109],
            [36, 47, 64, 72, 75, 76, 99, 110],
            [37, 46, 64, 72, 74, 76, 98, 110],
            [37, 44, 65, 71, 98, 111],
            [37, 43, 65, 70, 98, 111],
            [36, 43, 65, 70, 98, 103, 104, 111],
            [36, 41, 66, 67, 98, 99, 100, 101, 106, 110, 117, 118],
            [36, 40, 107, 109, 118, 119],
            [35, 39, 108, 110, 118, 119],
            [35, 39, 116, 118],
            [35, 38, 115, 117],
            [35, 38],
            [36, 38],
            [37, 38],
        ]
        var dots = Path()
        for (row, spans) in rows.enumerated() {
            for i in stride(from: 0, to: spans.count, by: 2) {
                for col in spans[i]..<spans[i+1] {
                    let p = point(CGFloat(col) * 3 - 178.5, 82.5 - CGFloat(row) * 3)
                    dots.addEllipse(in: CGRect(x: p.x - 0.75, y: p.y - 0.75, width: 1.5, height: 1.5))
                }
            }
        }
        return dots
    }()

    var body: some View {
        let from = origin.uppercased()
        let to = endpoint.uppercased()
        let a = Self.places[from], b = Self.places[to]
        let lilac = pigment(0xc5baff), mint = pigment(0x6fdec2)
        Canvas { context, size in
            let rect = Path(CGRect(origin: .zero, size: size))
            let background = Gradient(colors: [pigment(0x191a2a), pigment(0x2d2a54), pigment(0x182938)])
            context.fill(rect, with: .linearGradient(background, startPoint: .zero,
                endPoint: CGPoint(x: size.width, y: size.height)))
            let scale = min(size.width / 345, size.height / 215)
            context.translateBy(x: (size.width - 345 * scale) / 2, y: (size.height - 215 * scale) / 2)
            context.scaleBy(x: scale, y: scale)
            var grid = Path()
            for lon in stride(from: -180, through: 180, by: 30) {
                let top = Self.point(CGFloat(lon), 100), foot = Self.point(CGFloat(lon), -70)
                let mid = Self.point(CGFloat(lon), 15)
                let control = CGPoint(x: 2 * mid.x - (top.x + foot.x) / 2, y: mid.y)
                grid.move(to: top)
                grid.addQuadCurve(to: foot, control: control)
            }
            for y in stride(from: 16, through: 186, by: 34) {
                grid.move(to: CGPoint(x: 0, y: CGFloat(y)))
                grid.addLine(to: CGPoint(x: 345, y: CGFloat(y)))
            }
            context.stroke(grid, with: .color(lilac.opacity(0.105)), lineWidth: 0.6)
            let shades = Gradient(colors: [pigment(0x7371a9), pigment(0x9693da), pigment(0x688eaf)])
            context.fill(Self.land, with: .linearGradient(shades, startPoint: .zero,
                                                          endPoint: CGPoint(x: 0, y: 184)))

            let distance = hypot((a?.x ?? 0) - (b?.x ?? 0), (a?.y ?? 0) - (b?.y ?? 0))
            if let a, let b, distance > 0 {
                let height = min(min(a.y, b.y) * 1.38, 13 + distance * 0.32)
                let vertical = abs(a.x - b.x) < distance * 0.45
                let ctrl = CGPoint(x: (a.x + b.x) / 2 - (vertical ? height * 1.25 : 0),
                                   y: (a.y + b.y) / 2 - (vertical ? height * 0.3 : height))
                var route = Path()
                route.move(to: a)
                route.addQuadCurve(to: b, control: ctrl)
                context.stroke(route, with: .color(lilac.opacity(0.16)), lineWidth: 5.5)
                let flow = Gradient(colors: [lilac, .white, mint])
                context.stroke(route, with: .linearGradient(flow, startPoint: a, endPoint: b), lineWidth: 1.5)
            }
            func marker(_ p: CGPoint, _ color: Color, _ r: CGFloat) {
                context.light(at: p, radius: r * 5, color: color.opacity(0.68))
                context.stroke(disc(p, r * 2.1), with: .color(color.opacity(0.6)), lineWidth: 0.75)
                context.fill(disc(p, r + 1.1), with: .color(pigment(0x1c1c35)))
                context.fill(disc(p, r), with: .color(color))
            }
            let radius: CGFloat = distance < 16 ? 1.95 : 3.5
            if let a { marker(a, lilac, distance == 0 ? 4.5 : radius) }
            if let b { marker(b, mint, radius) }
        }
        .overlay(alignment: .bottomLeading) {
            HStack(spacing: 7) {
                Circle().fill(lilac).frame(width: 6, height: 6)
                Text(a == nil ? "—" : from)
                Image(systemName: "arrow.right").font(.caption2).foregroundStyle(.secondary)
                Circle().fill(mint).frame(width: 6, height: 6)
                Text(b == nil ? "—" : to)
            }
            .font(.caption.weight(.semibold))
            .foregroundStyle(.white)
            .padding(.leading, 14)
            .padding(.bottom, 10)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(MLS("路線示意圖，起點 %@，終點 %@", a == nil ? MLS("未選取") : from, b == nil ? MLS("未選取") : to))
        .allowsHitTesting(false)
    }
}
