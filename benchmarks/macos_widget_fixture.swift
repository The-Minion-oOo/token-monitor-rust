import AppKit
import Foundation
import SwiftUI
import WidgetKit

@main
struct WidgetFixture {
    @MainActor
    static func main() throws {
        guard CommandLine.arguments.count == 2 else {
            throw FixtureError.expectedSnapshot
        }
        let path = URL(fileURLWithPath: CommandLine.arguments[1])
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

        let layouts: [(WidgetFamily, Int, Int)] = [
            (.systemSmall, 170, 170), (.systemMedium, 360, 170), (.systemLarge, 360, 380),
        ]
        for (family, width, height) in layouts {
            let content = UsageWidgetView(snapshot: snapshot, date: now, family: family)
                .padding(14)
                .frame(width: CGFloat(width), height: CGFloat(height))
                .background(Color(nsColor: .windowBackgroundColor))
            let renderer = ImageRenderer(content: content)
            renderer.proposedSize = ProposedViewSize(width: CGFloat(width), height: CGFloat(height))
            guard let image = renderer.cgImage, image.width == width, image.height == height,
                  let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]),
                  png.count > 500 else {
                throw FixtureError.missingLayout
            }
        }
        let result = ["renderedWidgetSizes": "small, medium, large",
                      "todayTokens": snapshot.today.combined.tokens,
                      "allTimeTokens": snapshot.allTime.combined.tokens]
        print(String(decoding: try JSONEncoder().encode(result), as: UTF8.self))
    }
}

private enum FixtureError: Error {
    case expectedSnapshot
    case dayRollover
    case invalidRefresh
    case missingLayout
}
