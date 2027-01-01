# Edge Dock

[All features](../README.md#around-your-desktop) · **Where:** Settings → Window → Edge Dock · **Systems:** Windows, macOS, Linux (X11)

## Summary

The Edge Dock is a slim rail at the edge of your screen with your limits, usage and sessions. Point at it to open a card with the details. It's off until you turn it on.

## Details

### Using it

Push the pointer to the edge to reveal a hidden dock, then rest it on an item to open its card. Drag the open rail along its edge, to another edge or to another display. A rail dropped away from every edge floats where you left it and stays shown. A click on a card opens Sessions for a sessions item, refreshes for a refresh item, opens the system monitor for a computer item, and otherwise brings up the app.

The tray menu under **Edge Dock** can show or hide it, change the visibility mode and move it to any of the four edges.

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Visibility | Auto-hide, Always visible, Fullscreen auto-hide | Auto-hide |
| Reveal trigger area | Dock span, Near the handle only | Dock span |
| Show on all displays | On, Off | Off |
| Screen edge | Left, Right, Top, Bottom | Right |
| Display | Primary display or a named one | Primary display |
| Hide during fullscreen | On, Off | On |
| Quota history | On hover, On click, Off | On hover |
| Highlight low limits in colour | On, Off | Off |
| Show running indicator | On, Off | On |
| Size | Small (85%), Medium, Large (125%), Custom (75 to 150%) | Medium |
| Detail window size | Follow sidebar or the same sizes | Follow sidebar |
| Glass style | Same as widget, System, Transparent | Same as widget |

**Reveal trigger area** only shows for a mode that hides. **Display** is gone while **Show on all displays** is on. **Fullscreen auto-hide** keeps the rail open and folds it to its handle while an app is fullscreen, so it replaces **Hide during fullscreen**.

With **Show on all displays**, every display gets a dock with the same items, and each remembers where you dragged it.

### Items

**Items & indicators** is where you choose what the rail shows, up to 24 items:

- Usage for a Home period (tokens, and cost if you want)
- Live rate
- Sessions
- Cache hit rate
- A Refresh button
- Limits of one provider, with its quota window
- A part of this computer, or all devices, while the [system monitor](system-monitor.md) is on

A new dock shows the first three connected limits and follows them until you edit the list. A limits card can also offer to switch the Codex or Claude Code account when there is a choice.

### When there is no data

The dock shows readings the app already has. A limits item shows `--` until there is one. A saved display that is unplugged falls back to the primary display and returns when it's back. If the settings file can't be read, the dock says so and leaves the file alone.

### What is saved

Settings, item list and positions are in `edge-dock.json` in the app's data folder. The dock itself sends nothing over the network.

## How it works

```mermaid
flowchart LR
  F["surface_facts::Facts<br/>usage, quotas, sessions"] --> U["Dock::update"]
  S["edge-dock.json<br/>Layout"] --> U
  U --> C["items::cells"]
  C --> W["native::Window<br/>one per display"]
  P["Pointer"] --> H["hover::Hover"]
  H --> W
  W -->|"Event"| A["Action::Dock<br/>back to the app"]
```

1. `Dock::open` reads the saved `Layout`.
2. `Dock::update` runs when readings, style or an expiry time change, and `items::cells` turns each item into a rail cell and its card.
3. `Dock::place` keeps one `native::Window` for each display that needs a dock.
4. `Hover::update` decides between the handle, the open rail and a card.
5. A drag or click comes back as an `Event` that `Dock::handle` saves or acts on.

### Code preview

From [`src/windows/edge_dock/hover.rs`](../../src/windows/edge_dock/hover.rs):

```rust
const HANDLE_DELAY: Duration = Duration::from_millis(60);
const EDGE_DELAY: Duration = Duration::from_millis(140);
const CARD_DELAY: Duration = Duration::from_millis(70);
const HIDE_DELAY: Duration = Duration::from_millis(320);
```

These set how long the pointer waits on the handle, near the edge and on an item, and how long after it leaves the dock closes.

From [`src/windows/edge_dock.rs`](../../src/windows/edge_dock.rs):

```rust
    fn items(&self) -> Vec<Item> {
        let first = |card| match card {
            Card::Usage => Item::TODAY,
            Card::Sessions => Item::RECENT,
            Card::Limits => Item::QUOTA,
        };
        match (&self.items, self.order) {
            (Some(items), _) => items.clone(),
            (None, Some(order)) => order.map(first).to_vec(),
            (None, None) => {
                let connected = self.connected.iter().take(NEW_LIMITS);
                connected.copied().map(Item::limits).collect()
            }
        }
    }
```

An edited list wins, a dock from an earlier version keeps its three rows, and a new one follows the connected limits.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/edge_dock.rs`](../../src/windows/edge_dock.rs) | Settings, saved layout and state of the dock | `Dock` |
| [`src/windows/edge_dock/items.rs`](../../src/windows/edge_dock/items.rs) | Item kinds, the editor and what each card says | `Item` |
| [`src/windows/edge_dock/hover.rs`](../../src/windows/edge_dock/hover.rs) | Reveal and hide timing | `Hover` |
| [`src/windows/edge_dock/geometry.rs`](../../src/windows/edge_dock/geometry.rs) | Rail and card placement | `Geometry` |
| [`src/windows/edge_dock/places.rs`](../../src/windows/edge_dock/places.rs) | Which display has which dock | `Moved` |
| [`src/windows/edge_dock/native.rs`](../../src/windows/edge_dock/native.rs) | The dock windows | `Window` |

## Limits

- Not available on a Wayland session without X11. The tab and the tray submenu are hidden there.
- No plugin items.
- Dragging with a pointer on real displays still needs a check, as does scrolling a long rail.

## More

[Tray](tray.md) · [Floating Bubble](floating-bubble.md) · [Limits](limits.md) · [Sessions](sessions.md) · [System monitor](system-monitor.md)

Test results: [Windows Edge Dock](../WINDOWS_EDGE_DOCK.md)
