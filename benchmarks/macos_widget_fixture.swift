import AppKit
import CoreGraphics
import Foundation
import SwiftUI
import WidgetKit

@main
struct WidgetFixture {
    @MainActor
    static func main() throws {
        let arguments = Array(CommandLine.arguments.dropFirst())
        let mode = arguments.dropFirst().first
        guard arguments.count == 1
                || (arguments.count == 2 && (mode == "--render" || mode == "--render-quartz")) else {
            throw FixtureError.expectedSnapshot
        }
        let render = arguments.count == 2
        let path = URL(fileURLWithPath: arguments[0])
        let now = Date()
        guard let snapshot = WidgetSnapshot.read(path, now: now), !snapshot.needsRefresh(at: now) else {
            throw FixtureError.expectedSnapshot
        }
        guard let midnight = WidgetSnapshot.nextMidnight(after: now),
              WidgetSnapshot.read(path, now: midnight) == nil else {
            throw FixtureError.dayRollover
        }

        let next = WidgetSnapshot.nextRefresh(after: now)
        guard next > now, next <= midnight, next.timeIntervalSince(now) <= WidgetSnapshot.refreshInterval,
              snapshot.needsRefresh(at: snapshot.staleAt) else {
            throw FixtureError.invalidRefresh
        }

        let layouts: [(String, WidgetFamily, Int, Int)] = [
            ("small", .systemSmall, 170, 170),
            ("medium", .systemMedium, 360, 170),
            ("large", .systemLarge, 360, 380),
        ]
        var checkedSizes: [String] = []
        var renderedSizes: [String] = []
        for (name, family, width, height) in layouts {
            let view = UsageWidgetView(snapshot: snapshot, date: now, family: family)
            checkedSizes.append(name)
            if !render {
                _ = view.body
                continue
            }
            let content = view
                .padding(14)
                .frame(width: CGFloat(width), height: CGFloat(height))
                .background(Color(nsColor: .windowBackgroundColor))
            let renderer = ImageRenderer(content: content)
            renderer.proposedSize = ProposedViewSize(width: CGFloat(width), height: CGFloat(height))
            let image = if mode == "--render-quartz" {
                quartzImage(renderer, width: width, height: height)
            } else {
                renderer.cgImage
            }
            guard let image, image.width == width, image.height == height,
                  let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]),
                  png.count > 500 else {
                throw FixtureError.missingLayout
            }
            renderedSizes.append(name)
        }
        let result = ["widgetSizesChecked": checkedSizes.joined(separator: ", "),
                      "renderedWidgetSizes": renderedSizes.joined(separator: ", "),
                      "todayTokens": snapshot.today.combined.tokens,
                      "allTimeTokens": snapshot.allTime.combined.tokens]
        print(String(decoding: try JSONEncoder().encode(result), as: UTF8.self))
    }

    @MainActor
    private static func quartzImage<Content: View>(
        _ renderer: ImageRenderer<Content>, width: Int, height: Int
    ) -> CGImage? {
        let size = CGSize(width: CGFloat(width), height: CGFloat(height))
        guard let colorSpace = CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(
                data: nil,
                width: width,
                height: height,
                bitsPerComponent: 8,
                bytesPerRow: width * MemoryLayout<UInt32>.stride,
                space: colorSpace,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
              ) else { return nil }
        context.clear(CGRect(origin: .zero, size: size))
        var drewWidget = false
        renderer.render(rasterizationScale: 1) { drawnSize, draw in
            guard drawnSize == size else { return }
            draw(context)
            drewWidget = true
        }
        let pixelCount = width * height
        guard drewWidget,
              let pixels = context.data?.bindMemory(to: UInt32.self, capacity: pixelCount) else { return nil }
        let minimumVariedPixels = max(32, pixelCount / 200)
        var colors: [UInt32: Int] = [:]
        for index in 0..<pixelCount {
            colors[pixels[index], default: 0] += 1
        }
        guard let peak = colors.values.max(),
              pixelCount - peak >= minimumVariedPixels else { return nil }
        return context.makeImage()
    }
}

private enum FixtureError: Error {
    case expectedSnapshot
    case dayRollover
    case invalidRefresh
    case missingLayout
}
