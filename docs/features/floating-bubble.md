# Floating Bubble

[All features](../README.md#around-your-desktop) · **Where:** Settings → Window → Bubble · **Systems:** Windows, macOS, Linux (X11)

## Summary

The bubble is a small window you can drag anywhere. It shows an icon, your tokens or cost, or a tiny chart of limits, and a click opens the app. It's off until you turn it on.

## Details

### Using it

Click the bubble to open Home. Drag it to move it. With the bubble on screen, pressing Escape in the main window hides the window, which leaves just the bubble.

With **Open on** set to **Hover (preview)**, resting the pointer on the bubble for a quarter of a second also shows the window beside it without taking focus. A click still opens it.

The bubble is hidden in tray-only mode and while the window is pinned to the desktop. It also hides on a display where an app is fullscreen.

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Open on | Click, Hover (preview) | Click |
| Bubble display | Icon only, nine usage texts, six drawn readouts, Custom… | Icon only |

The usage texts are tokens, cost, or both, for Today, This Month or Total. The drawn readouts are:

| Choice | What it shows |
| --- | --- |
| Limits: first two tools' primary quotas | Two percentages |
| Live rate (tok/s) | Tokens per second |
| Limit bars: lowest session remaining | The tool with the least left in its session |
| Limit bars: lowest weekly remaining | The same for the week |
| Limit bars: first two tools' primary quotas | One bar for each of two tools |
| Limit bars: lowest remaining limit | The tool with the least left in either |

**Custom…** opens an editor for your own row of items, such as icons, bars, percentages, reset times, tokens, cost, the live rate and your own text. It has a live preview. The tray icon uses the same editor with its own items.

**Reset position** appears once you've moved the bubble and puts it back at the right edge. On Windows, **Keep above taskbar (Experimental)** under Window → Main Window also applies to the bubble.

### When there is no data

A usage text shows a dash until there is a number. A drawn readout uses readings the app already has, so choosing one never starts a request to a provider. Without one you see the app's icon.

### What is saved

The choices and position are in `floating-bubble.json` in the app's data folder. The position is kept for its display. If that display is gone, the bubble uses the primary one and goes back later. Text you type in the custom editor is saved when you pause. The bubble sends nothing over the network.

## How it works

```mermaid
flowchart LR
  F["surface_facts::Facts"] --> U["Bubble::update"]
  S["floating-bubble.json<br/>Layout"] --> U
  U --> R["Readout<br/>text or drawn parts"]
  R --> W["native::Window"]
  W -->|"click"| O["Action::Show"]
  W -->|"drag"| M["Action::MoveBubble"]
  W -->|"hover"| P["Action::PreviewBubble"]
  M --> S
```

1. `Bubble::open` reads the saved `Layout`.
2. `Bubble::update` builds a `Readout` from the current usage, or lets the composition reader resolve a drawn layout.
3. `native::Window` draws it and reports clicks, drags and hovers.
4. A drag ends in `Bubble::move_to`, which saves the new `Position`.
5. A hover preview goes through `Popover::preview` to place the main window beside the bubble.

### Code preview

From [`src/windows/bubble.rs`](../../src/windows/bubble.rs):

```rust
        self.available = available;
        if !self.saved.enabled {
            self.window = None;
            self.dirty = true;
            return;
        }
```

A turned-off bubble has no window at all.

From [`src/windows/bubble.rs`](../../src/windows/bubble.rs):

```rust
    fn content(&self) -> Content {
        if self.drawn.is_some() {
            return Content::Drawn;
        }
        self.content.unwrap_or(if self.show_tokens {
            Content::Tokens
        } else {
            Content::Icon
        })
    }
```

A drawn readout wins over a text one, and older settings that only said "show tokens" keep working.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/bubble.rs`](../../src/windows/bubble.rs) | Settings, saved layout and what the bubble shows | `Bubble` |
| [`src/windows/bubble/native.rs`](../../src/windows/bubble/native.rs) | The small window, clicks, drag and hover | `Window` |
| [`src/windows/popover.rs`](../../src/windows/popover.rs) | Places the window beside the bubble for a preview | `Popover` |
| [`src/windows/composition.rs`](../../src/windows/composition.rs) | Drawn readouts and the custom editor | `Drawn` |

## Limits

- Not available on a Wayland session without X11.
- No choice that follows the most recent tool, no plugin items, no account or this-device-only rate items.
- The drawn readouts haven't been compared with Javis on a real desktop yet.

## More

[Tray](tray.md) · [Edge Dock](edge-dock.md) · [Main window](main-window.md) · [Live rate](live-rate.md)

Test results: [Windows floating bubble](../WINDOWS_FLOATING_BUBBLE.md)
