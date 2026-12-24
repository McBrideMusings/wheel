import SwiftUI
import WheelKit

/// Chart layouts by source and width, so a redraw lays nothing out again.
@MainActor
enum ChartLayouts {
    /// The width a chart is measured at to learn its height and legend before it has bounds.
    static let nominal = 600.0
    private static var cache: [String: ChartResult] = [:]

    static func result(_ source: String, width: Double, height: Double, textSize: Double) -> ChartResult {
        let key = "\(Int(width.rounded()))|\(height)|\(textSize)|\(source)"
        if let hit = cache[key] { return hit }
        if cache.count > 64 { cache.removeAll() }
        let result = chart(source: source, width: width, height: height, textSize: textSize)
        cache[key] = result
        return result
    }
}

/// A `wheel-charts` layout painted with Canvas, for a reply's chart fence and the page Chart
/// component. Each drawn value is an accessibility element where it is drawn.
struct ChartSceneView: View {
    let source: String
    var height = 200.0
    @ScaledMetric(relativeTo: .caption2) private var textSize = 10.0

    var body: some View {
        let measured = ChartLayouts.result(source, width: ChartLayouts.nominal, height: height, textSize: textSize)
        if let scene = measured.scene {
            VStack(alignment: .leading, spacing: 6) {
                GeometryReader { geometry in
                    let fitted = ChartLayouts.result(source, width: geometry.size.width, height: height, textSize: textSize).scene ?? scene
                    ZStack(alignment: .topLeading) {
                        Canvas { context, _ in
                            for item in fitted.items { paint(item, in: &context) }
                        }
                        .accessibilityHidden(true)
                        ForEach(Array(fitted.data.enumerated()), id: \.offset) { _, datum in
                            Color.clear
                                .frame(width: max(datum.w, 1), height: max(datum.h, 1))
                                .offset(x: datum.x, y: datum.y)
                                .accessibilityElement()
                                .accessibilityLabel(datum.label)
                        }
                    }
                }
                .frame(height: scene.height)
                if !scene.legend.isEmpty { legend(scene.legend) }
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel(scene.description.isEmpty ? "Chart" : scene.description)
        } else if let error = measured.error {
            Text(error).font(.caption).foregroundStyle(.secondary)
        }
    }

    private func legend(_ entries: [ChartLegend]) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 12) {
                ForEach(Array(entries.enumerated()), id: \.offset) { _, entry in
                    HStack(spacing: 4) {
                        RoundedRectangle(cornerRadius: 2).fill(color(entry.color)).frame(width: 8, height: 8)
                        Text(entry.name).font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
        }
    }

    private func color(_ c: ChartColor) -> Color {
        switch c {
        case .value(let rgb):
            Color(red: Double((rgb >> 16) & 0xFF) / 255, green: Double((rgb >> 8) & 0xFF) / 255, blue: Double(rgb & 0xFF) / 255)
        case .grid: .primary.opacity(0.10)
        case .axis: .primary.opacity(0.28)
        case .text: .primary
        case .dim: .secondary
        }
    }

    private func path(_ points: [ChartPoint]) -> Path {
        var path = Path()
        for (i, p) in points.enumerated() {
            if i == 0 { path.move(to: CGPoint(x: p.x, y: p.y)) } else { path.addLine(to: CGPoint(x: p.x, y: p.y)) }
        }
        return path
    }

    private func paint(_ item: ChartItem, in context: inout GraphicsContext) {
        switch item {
        case .rect(let x, let y, let w, let h, let c, let radius):
            context.fill(Path(roundedRect: CGRect(x: x, y: y, width: w, height: h), cornerRadius: radius), with: .color(color(c)))
        case .line(let points, let c, let width, let dashed):
            context.stroke(path(points), with: .color(color(c)), style: StrokeStyle(lineWidth: width, dash: dashed ? [5, 3] : []))
        case .polygon(let points, let c, let opacity):
            var shape = path(points)
            shape.closeSubpath()
            context.fill(shape, with: .color(color(c).opacity(opacity)))
        case .circle(let cx, let cy, let r, let c):
            context.fill(Path(ellipseIn: CGRect(x: cx - r, y: cy - r, width: 2 * r, height: 2 * r)), with: .color(color(c)))
        case .text(let x, let y, let text, let size, let anchor, let c):
            let at: UnitPoint = switch anchor {
            case .start: .leading
            case .middle: .center
            case .end: .trailing
            }
            context.draw(Text(text).font(.system(size: size)).foregroundStyle(color(c)), at: CGPoint(x: x, y: y), anchor: at)
        }
    }
}
