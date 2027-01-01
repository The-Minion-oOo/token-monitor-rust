# Notch Panel and widgets

[All features](../README.md#around-your-desktop) · **Where:** Settings → Window → Main Window · **Systems:** macOS

## Summary

Two extras for a Mac. The Notch Panel shows running and waiting Codex sessions at the top of the screen, and the widgets show your usage on the desktop. Both are off until you turn them on.

## Details

### Notch Panel

The panel only appears while a Codex session is running or waiting for you. It shows both counts. Point at it to see it grow, and click to open it and read today's tokens. It closes again shortly after the pointer leaves.

| Setting | Choices | Default |
| --- | --- | --- |
| Show the Notch Panel | On, Off | Off |
| Entry shape | Auto, Notch, Pill | Auto once turned on |

**Auto** wraps around the camera housing where there is one and draws a pill elsewhere. The choice is saved in `notch-panel.json`. The panel reads the Codex session files on this Mac and sends nothing.

### Widgets

Turn on **Share usage with the widgets**, then add **Token Monitor Rust** from the widget gallery. It needs macOS 14 or later and a signed build of the app. The card doesn't show on a build that can't share.

| Size | What it shows |
| --- | --- |
| Small | Today's tokens and estimated cost |
| Medium | Today, plus Codex and Claude Code |
| Large | Today, this month and all time, plus Codex and Claude Code today |

### What the widgets get

The app writes `widget-usage.json` into a folder that only the app and its widgets share. It holds token counts, estimated costs in US dollars and unpriced token counts, in total and for Codex and Claude Code. No session text, project names or keys. Turning sharing off clears it. Nothing goes over the network.

### When data is old

| Case | What you see |
| --- | --- |
| Sharing off, or nothing for today yet | "Waiting for usage" |
| The app couldn't trust its reports, or the data is an hour old | The numbers with "Last good update" |
| After midnight | "Waiting for usage" until the app writes the new day |

If writing fails, the settings card says the widgets could not be updated.

## How it works

```mermaid
flowchart LR
  R["Today, month, all time reports"] --> C["Companions::take"]
  C --> P["widget::Publisher"]
  P --> J["widget-usage.json<br/>app group"]
  P --> B["Reload bridge"]
  B --> K["WidgetKit widgets"]
  J --> K
  X["Codex session files"] --> W["Watcher"]
  W --> N["Notch panel"]
```

1. `Companions::take` receives the three reports and passes them to the widgets.
2. `Publisher::record` hands a snapshot to a worker thread, which writes the file and asks WidgetKit to reload, at most every 30 seconds for ordinary updates.
3. `UsageTimeline` in Swift reads the file and refreshes every 15 minutes and at midnight.
4. For the notch, `Watcher` scans Codex activity every 2 seconds, and `notch_geometry::layout` places the panel.

### Code preview

From [`src/notch_geometry.rs`](../../src/notch_geometry.rs):

```rust
    let camera = screen.camera();
    let attached = mode == NotchMode::Notch || (mode == NotchMode::Auto && camera.is_some());
```

The panel attaches to the top edge when you ask for a notch, or when Auto finds a camera housing.

From [`native/macos/widget/UsageSnapshot.swift`](../../native/macos/widget/UsageSnapshot.swift):

```swift
    static let refreshInterval: TimeInterval = 15 * 60
    static let staleInterval: TimeInterval = 60 * 60
```

The widget checks again every quarter hour and marks data as old after an hour.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/mac/companions/mod.rs`](../../src/windows/mac/companions/mod.rs) | Settings cards and wiring | `Companions` |
| [`src/windows/mac/companions/notch.rs`](../../src/windows/mac/companions/notch.rs) | Panel behaviour and content | `Notch` |
| [`src/windows/mac/companions/panel.rs`](../../src/windows/mac/companions/panel.rs) | The native macOS panel | `NativePanel` |
| [`src/windows/mac/companions/widget.rs`](../../src/windows/mac/companions/widget.rs) | Writes the widget data | `Publisher` |
| [`src/notch_geometry.rs`](../../src/notch_geometry.rs) | Panel size and position | `layout` |
| [`native/macos/widget/UsageSnapshot.swift`](../../native/macos/widget/UsageSnapshot.swift) | What the widget reads and accepts | `WidgetSnapshot` |
| [`native/macos/widget/UsageWidget.swift`](../../native/macos/widget/UsageWidget.swift) | Widget timeline | `UsageTimeline` |

## Limits

- The Notch Panel is for Codex sessions only. It has no pages, limits or gestures.
- A copy with its own separate profile doesn't share with the widgets.
- The signed widget gallery and live refresh haven't been checked yet.

## More

[Tray](tray.md) · [iCloud sync](icloud-sync.md) · [Sessions](sessions.md)

Older notes and checks: [Desktop guide](../DESKTOP_GUIDE.md) · [Desktop parity](../DESKTOP_PARITY.md)
