import SwiftUI
import WidgetKit

struct UsageWidgetView: View {
    let snapshot: WidgetSnapshot?
    let date: Date
    let family: WidgetFamily

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label("Token Monitor", systemImage: "chart.bar.fill")
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
            if let snapshot {
                switch family {
                case .systemLarge:
                    periodRow("Today", snapshot.today.combined)
                    periodRow("This month", snapshot.month.combined)
                    periodRow("All time", snapshot.allTime.combined)
                    Divider()
                    toolRows(snapshot.today)
                case .systemMedium:
                    HStack(alignment: .center, spacing: 12) {
                        headline(snapshot.today.combined)
                        Divider()
                        toolRows(snapshot.today)
                    }
                default:
                    headline(snapshot.today.combined)
                }
                if snapshot.needsRefresh(at: date) {
                    Label("Last good update", systemImage: "clock")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            } else {
                Text("Waiting for usage")
                    .font(.headline)
                Text("Turn on widget sharing in Token Monitor Rust.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }

    private func headline(_ total: WidgetTotals) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text("Today")
                .font(.caption)
                .foregroundStyle(.secondary)
            Text(total.tokenLabel)
                .font(.system(.title2, design: .rounded).weight(.semibold))
                .monospacedDigit()
                .lineLimit(1)
                .minimumScaleFactor(0.5)
                .accessibilityLabel("\(total.tokenLabel) tokens")
            Text(total.costLabel)
                .font(.caption)
                .foregroundStyle(.secondary)
                .accessibilityLabel("Estimated cost \(total.costLabel)")
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func periodRow(_ label: String, _ total: WidgetTotals) -> some View {
        HStack(spacing: 8) {
            Text(label)
                .foregroundStyle(.secondary)
            Spacer(minLength: 4)
            Text(total.tokenLabel)
                .fontWeight(.semibold)
                .monospacedDigit()
                .lineLimit(1)
                .minimumScaleFactor(0.5)
            Text(total.costLabel)
                .foregroundStyle(.secondary)
        }
        .font(.caption)
        .accessibilityElement(children: .combine)
    }

    private func toolRows(_ usage: WidgetUsage) -> some View {
        VStack(spacing: 6) {
            periodRow("Codex", usage.codex)
            periodRow("Claude Code", usage.claude)
        }
    }
}
