import Foundation

let widgetKind = "io.github.theminionooo.token-monitor-rust.usage"
let widgetGroupKey = "TokenMonitorRustWidgetGroup"
let widgetFile = "widget-usage.json"
let widgetFileLimit = 8192

struct WidgetTotals: Codable {
    let tokens: String
    let estimatedUsd: Double?
    let unpricedTokens: String

    var valid: Bool {
        Self.isCount(tokens) && Self.isCount(unpricedTokens)
            && (estimatedUsd.map { $0.isFinite && $0 >= 0 } ?? true)
    }

    private static func isCount(_ value: String) -> Bool {
        !value.isEmpty && value.utf8.count <= 39 && value.utf8.allSatisfy { (48...57).contains($0) }
    }

    var tokenLabel: String {
        UInt64(tokens).map { $0.formatted() } ?? tokens
    }

    var costLabel: String {
        guard let estimatedUsd, tokens == "0" || unpricedTokens != tokens else { return "—" }
        let amount = estimatedUsd.formatted(.currency(code: "USD"))
        return unpricedTokens == "0" ? amount : "\(amount)+"
    }
}

struct WidgetUsage: Codable {
    let combined: WidgetTotals
    let codex: WidgetTotals
    let claude: WidgetTotals

    var valid: Bool { combined.valid && codex.valid && claude.valid }
}

struct WidgetSnapshot: Codable {
    static let schema = 1
    static let refreshInterval: TimeInterval = 15 * 60
    static let staleInterval: TimeInterval = 60 * 60

    let schemaVersion: Int
    let updatedAt: Int64
    let day: String
    let stale: Bool
    let today: WidgetUsage
    let month: WidgetUsage
    let allTime: WidgetUsage

    var updated: Date { Date(timeIntervalSince1970: TimeInterval(updatedAt)) }
    var staleAt: Date { updated.addingTimeInterval(Self.staleInterval) }

    static func localDay(_ date: Date, calendar: Calendar = localCalendar) -> String {
        let day = calendar.dateComponents([.year, .month, .day], from: date)
        return String(format: "%04d-%02d-%02d", day.year ?? 0, day.month ?? 0, day.day ?? 0)
    }

    static var localCalendar: Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .current
        return calendar
    }

    static func nextMidnight(after date: Date, calendar: Calendar = localCalendar) -> Date? {
        calendar.date(byAdding: .day, value: 1, to: calendar.startOfDay(for: date))
    }

    static func nextRefresh(after now: Date, calendar: Calendar = localCalendar) -> Date {
        let regular = now.addingTimeInterval(refreshInterval)
        return min(regular, nextMidnight(after: now, calendar: calendar) ?? regular)
    }

    static func read(_ path: URL?, now: Date, calendar: Calendar = localCalendar) -> Self? {
        guard let path, (try? path.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true,
              let file = try? FileHandle(forReadingFrom: path) else { return nil }
        defer { try? file.close() }
        guard let bytes = try? file.read(upToCount: widgetFileLimit + 1), bytes.count <= widgetFileLimit,
              let snapshot = try? JSONDecoder().decode(Self.self, from: bytes), snapshot.schemaVersion == schema,
              snapshot.today.valid, snapshot.month.valid, snapshot.allTime.valid,
              snapshot.day == localDay(now, calendar: calendar), snapshot.updatedAt > 0,
              snapshot.updated.timeIntervalSince(now) <= 300 else { return nil }
        return snapshot
    }

    func needsRefresh(at now: Date) -> Bool {
        stale || now >= staleAt
    }

    static func preview(at date: Date) -> Self {
        let codex = WidgetTotals(tokens: "1800", estimatedUsd: 0.03, unpricedTokens: "0")
        let claude = WidgetTotals(tokens: "1200", estimatedUsd: 0.02, unpricedTokens: "0")
        let usage = WidgetUsage(
            combined: WidgetTotals(tokens: "3000", estimatedUsd: 0.05, unpricedTokens: "0"),
            codex: codex,
            claude: claude
        )
        return Self(schemaVersion: schema, updatedAt: Int64(date.timeIntervalSince1970), day: localDay(date),
                    stale: false, today: usage, month: usage, allTime: usage)
    }
}
