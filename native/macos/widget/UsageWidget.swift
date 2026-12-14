import Foundation
import SwiftUI
import WidgetKit

struct UsageEntry: TimelineEntry {
    let date: Date
    let snapshot: WidgetSnapshot?
}

struct UsageTimeline: TimelineProvider {
    func placeholder(in context: Context) -> UsageEntry {
        let date = Date()
        return UsageEntry(date: date, snapshot: WidgetSnapshot.preview(at: date))
    }

    func getSnapshot(in context: Context, completion: @escaping (UsageEntry) -> Void) {
        completion(context.isPreview ? placeholder(in: context) : currentEntry())
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<UsageEntry>) -> Void) {
        let current = currentEntry()
        let date = WidgetSnapshot.nextRefresh(after: current.date)
        var entries = [current]
        if let snapshot = current.snapshot, let midnight = WidgetSnapshot.nextMidnight(after: current.date) {
            if !snapshot.needsRefresh(at: current.date), snapshot.staleAt < midnight {
                entries.append(UsageEntry(date: snapshot.staleAt, snapshot: snapshot))
            }
            entries.append(UsageEntry(date: midnight, snapshot: nil))
        }
        completion(Timeline(entries: entries, policy: .after(date)))
    }

    private func currentEntry() -> UsageEntry {
        let date = Date()
        let group = Bundle.main.object(forInfoDictionaryKey: widgetGroupKey) as? String
        let path = group.flatMap { FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: $0) }
        return UsageEntry(date: date, snapshot: WidgetSnapshot.read(path?.appendingPathComponent(widgetFile), now: date))
    }
}

@main
struct UsageWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: widgetKind, provider: UsageTimeline()) { entry in
            UsageWidgetRoot(entry: entry)
        }
        .configurationDisplayName("Token Monitor Rust")
        .description("See Codex and Claude Code usage and estimated costs.")
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
    }
}

private struct UsageWidgetRoot: View {
    @Environment(\.widgetFamily) private var family
    let entry: UsageEntry

    var body: some View {
        UsageWidgetView(snapshot: entry.snapshot, date: entry.date, family: family)
            .containerBackground(.background, for: .widget)
    }
}
