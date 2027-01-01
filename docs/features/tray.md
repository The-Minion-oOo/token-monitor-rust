# Tray icon, menu bar and popover

[All features](../README.md#around-your-desktop) · **Where:** Settings → Window → Tray, or right-click the tray icon · **Systems:** Windows, macOS, Linux

## Summary

The tray icon (the menu bar item on a Mac) brings the app back and can show your usage or limits. Its menu opens any page and changes what the icon says. A new installation shows just the app icon, plus today's tokens beside it in a Mac menu bar.

## Details

### Clicks and hover

| Action | What happens |
| --- | --- |
| Click | Brings the main window to the front. In tray-only mode a second click hides it |
| Hover | A tooltip with the readings, as far as they fit |
| Right-click | The menu |

### The menu

**Refresh Now**, **Open View** (Home, Projects, Sessions, Limits, Devices, Trends, Status), **Dashboard**, the yearly recap in its season, a Codex or Claude Code account list when there are several, **Tray Display**, **Window Presentation**, **Edge Dock** (where it can run), the readouts, the version, **Settings…**, **Restart without plugins** and **Quit Token Monitor**.

If a refresh you started from the menu fails, you get a notification with the reason. Other refreshes don't notify.

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| System Tray | On, Off | On |
| Tray text | Tokens, cost or both for Today, This Month or Total; limit and rate drawings; Icon only; Custom… | Icon only (new Mac: Tokens Today) |
| Show Token Monitor badge on provider icons | On, Off | Off |
| Tray-only mode | On, Off | Off |
| Hide taskbar icon | On, Off | Off |

A profile from an earlier version keeps today's tokens and cost, or whatever you chose.

With **Custom…** you build the icon from your own items (the same editor as the [Floating Bubble](floating-bubble.md)). Below it, **Tooltip and menu** sets the text rows: **Usage range**, **Show tokens**, **Show estimated cost**, **Usage layout** (Combined or By tool) and **Show Codex quota**.

For a usage choice the icon is the logo of the tool with the most tokens, or the highest cost. On a Mac the numbers stand beside the icon.

### Tray-only mode (the popover)

The main window leaves the taskbar. A click on the icon opens it next to the icon, and it closes when it loses focus. It can't be maximized there. Leaving the mode puts the window back where it was.

With the tray icon off, closing the main window quits the app.

### When there is no data

Usage reads as unavailable until there is a scan. Partly priced usage says how many tokens are unpriced. A drawing without a reading falls back to the app icon. Limits come from readings the app already has.

### What is saved

`tray-layout.json` (what it shows) and `tray-presence.json` (shown or not, tray-only) in the app's data folder. Nothing is sent anywhere.

## How it works

```mermaid
flowchart LR
  F["surface_facts::Facts"] --> U["Surface::update"]
  S["tray-layout.json"] --> U
  U --> I["Icon picture"]
  U --> R["Rows for tooltip and menu"]
  I --> T["Tray icon"]
  R --> T
  T -->|"click"| A["Action::Toggle"]
  T -->|"menu"| M["MenuCommands<br/>MenuAction"]
```

1. `Surface::new` builds the menu with `MenuCommands::new` and registers click handlers.
2. `Surface::update` runs when readings or style change. `Layout::readouts` writes the text rows.
3. `Image::next` redraws the icon only when its content, colours or size changed.
4. Linux uses a StatusNotifierItem in `src/windows/unix/tray.rs`.
5. In tray-only mode `Popover::open_at_tray` places the window and `Popover::closes_in` decides when to hide it.

### Code preview

From [`src/windows/popover.rs`](../../src/windows/popover.rs):

```rust
const COLLAPSE_DELAY: Duration = Duration::from_millis(200);
/// Focus can bounce through the shell while the tray opens the window.
const FOCUS_GRACE: Duration = Duration::from_millis(250);
/// Windows briefly reports no focused window during a switch.
const FOCUS_SWITCH: Duration = Duration::from_millis(50);
/// A tray click takes focus first, so its own click must not reopen the window.
const TRAY_CLICK: Duration = Duration::from_millis(750);
```

These waits keep the popover from closing or reopening by accident while focus moves around.

From [`src/windows/tray.rs`](../../src/windows/tray.rs):

```rust
    fn normalized(self) -> Self {
        Self {
            tray_only: self.tray_only && self.show_icon,
            ..self
        }
    }
```

Tray-only mode can't stay on without an icon, so you can't lose the window.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/tray.rs`](../../src/windows/tray.rs) | Menu, presets, tooltip, settings | `Surface` |
| [`src/windows/popover.rs`](../../src/windows/popover.rs) | The window above the tray icon | `Popover` |
| [`src/windows/unix/tray.rs`](../../src/windows/unix/tray.rs) | Linux tray and notifications | `icon_size` |
| [`src/windows/mac/tray.rs`](../../src/windows/mac/tray.rs) | Menu bar details and notifications | `notify` |
| [`src/tray_quota.rs`](../../src/tray_quota.rs) | Reads Codex quota from local session logs | `Sources` |

## Limits

- On Linux it needs a panel that shows StatusNotifierItem icons. Without one, or on Wayland without X11, closing or hiding minimizes the window.
- A Windows tray icon is square and small, so one to three custom items work best.
- Clicking, focus changes and keyboard use on a real Windows taskbar still need a check.

## More

[Main window](main-window.md) · [Floating Bubble](floating-bubble.md) · [Edge Dock](edge-dock.md) · [Codex accounts](codex-accounts.md) · [Recap](recap.md)

Test results: [Windows tray readouts](../WINDOWS_TRAY_READOUTS.md)
