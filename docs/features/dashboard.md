# Dashboard window

[All features](../README.md#dashboard) · **Where:** view menu at the bottom of the main window → Dashboard · **Systems:** Windows, macOS, Linux

## Summary

The Dashboard is a second, larger window with tabs for your overview, trends, subscriptions and recap. The Overview tab shows your total for the chosen dates, what is running now, and where the usage went. It reads the same usage data as the main window.

## Details

### Opening it

Open the view menu at the bottom of the main window and choose **Dashboard**, the last item. The Trends view in the main window opens this window too when you select its chart.

The tray menu's **Dashboard** item is something else: it opens the Overview view inside the main window.

### Header and tabs

| Control | What it does |
| --- | --- |
| Device picker | Shows only when a connected or hosted Hub knows other devices. Choose All devices, this computer or one other device |
| Date buttons | DAY, YDAY, WEEK, 7D, 30D, MONTH, TOTAL. They scroll sideways when they don't fit |
| Overview, Trends, Subscriptions, Recap | Always there |
| System | Shows when the [System Monitor](system-monitor.md) is turned on |
| Leaderboard | Shows when the [Leaderboard](leaderboard.md) view is turned on |
| Plugin tabs | A running plugin can add one, for example [Model Intelligence](model-intelligence.md). Tabs that don't fit go into a menu |
| Refresh, settings, minimize, close | At the right end |

The date buttons are hidden on Subscriptions, System, Leaderboard and Recap. They show on Trends too, but Trends follows its own range buttons.

### Overview tab

| Part | What it shows |
| --- | --- |
| Total tokens | The total and estimated cost, a colored usage bar, time and messages |
| Live Velocity | Output tokens per second, or total tokens per minute after you select the figure. A line covers the last five minutes, with each model's rate below |
| Stage | [Live Flow](live-flow.md), or the 2D or 3D [activity calendar](activity.md) |
| Limits | Your limit accounts, least remaining first unless you set an order |
| History summary | Total tokens, total cost, active days, current streak, active time, peak day, top model and messages. It covers your local history and does not change with the date buttons |
| Sessions list | All, Running, Workspaces or Devices |
| Attribution | Share of each tool or model, by tokens or cost |

Selecting a session, group, workspace, tool, model or device opens a drawer over the window. A group lists its sessions, and opening one leads back to the group. Escape or a click on the dimmed page closes the drawer. Subagents, Codex reviews and Grok bot activity share one row, as in [Sessions](sessions.md).

The usage bar splits input, cache and output tokens when you group it by token type. Older totals with no saved split show as Unclassified.

### Settings

The gear opens Dashboard settings.

| Setting | Choices | Default |
| --- | --- | --- |
| Follow main app (date buttons) | On, Off | Off |
| Date buttons to show | Any of the seven, at least one | All seven |
| Live Velocity | On, Off | On |
| Limits | On, Off | On |
| Highlight low limits | On, Off | On |
| Limit provider order | Drag to order, or automatic | Least remaining first |
| Usage bar grouping | AI tools, Token types | AI tools |
| Live Flow animation | Synchronized, Staggered | Synchronized |
| Live Flow hover details | On, Off | On |
| Display mode | Floating above apps, Normal window, Desktop pinned | Normal window |
| Background | Same as widget, and the materials your system offers | Same as widget |

Desktop pinned keeps the window at its current position and size, so it can't be resized or maximized. On Windows the background choices are Solid, Acrylic, Mica, Mica Alt and Accent Blur, depending on what Windows and its transparency settings allow. **Open app settings** goes to the main settings.

### When data is missing

A figure that isn't known shows a dash. While Windows or the logs are still being read you see a short status such as "Reading workspace usage…". If another device did not report, the page says it shows usage from available devices.

### What is saved

The choices above go to `dashboard-settings.json` and the window position and size to `dashboard-window.json`, both in the app's data folder. The selected date button and tab are not saved. This window sends nothing anywhere by itself. Other devices' figures arrive through the [Hub](connect-to-a-hub.md) connection you set up.

## How it works

```mermaid
flowchart LR
  A["Collector<br/>reads tool logs"] --> B["TrayApp<br/>builds frames"]
  H["Hub feed<br/>other devices"] --> B
  B --> C["Window<br/>dashboard_window.rs"]
  C --> D["WindowContent<br/>shared with the viewport"]
  D --> E["header and tab page"]
  E -->|"Action"| B
```

1. `Window::open` builds a deferred egui viewport, and `Window::declare` draws it each frame.
2. `TrayApp::prepare_dashboard_overview` in `dashboard.rs` makes an `OverviewFrame`, which is published to the window only when it differs from the last one.
3. `header::draw` handles the tabs, date buttons and device picker. Clicks go back to the app as `Action` values.
4. `Window::watch` asks the collector for detail only while the visible page needs it.
5. `OverviewFrame::draw` lays out the cards and opens the drawer through `dashboard_details::View`.

### Code preview

From [`src/windows/dashboard_window.rs`](../../src/windows/dashboard_window.rs):

```rust
    /// Whether the page shows the chosen dates.
    fn dated(self) -> bool {
        !matches!(
            self,
            Self::Subscriptions | Self::System | Self::Recap | Self::Leaderboard
        )
    }
```

This decides which tabs show the date buttons.

From [`src/windows/dashboard_dates.rs`](../../src/windows/dashboard_dates.rs):

```rust
    pub(super) fn can_toggle(self, index: usize) -> bool {
        !self.follow_main
            && (!self.visible[index] || self.visible.into_iter().filter(|on| *on).count() > 1)
    }
```

You can't hide the last date button, and the choice is locked while it follows the main app.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/dashboard_window.rs`](../../src/windows/dashboard_window.rs) | The window, its tabs, saved choices and publishing | `Window` |
| [`src/windows/dashboard_window/header.rs`](../../src/windows/dashboard_window/header.rs) | Tabs, date buttons, caption buttons | `Header` |
| [`src/windows/dashboard_window/devices.rs`](../../src/windows/dashboard_window/devices.rs) | Device picker and per-device totals | `State` |
| [`src/windows/dashboard_window/settings_popup.rs`](../../src/windows/dashboard_window/settings_popup.rs) | Dashboard settings | `draw_settings` |
| [`src/windows/dashboard.rs`](../../src/windows/dashboard.rs) | Overview tab | `OverviewFrame` |
| [`src/windows/dashboard_details.rs`](../../src/windows/dashboard_details.rs) | What the drawer shows | `Item` |
| [`src/windows/dashboard_drawer.rs`](../../src/windows/dashboard_drawer.rs) | The drawer itself | `Drawer` |
| [`src/windows/dashboard_display_mode.rs`](../../src/windows/dashboard_display_mode.rs) | Normal, floating and pinned | `Mode` |
| [`src/windows/dashboard_dates.rs`](../../src/windows/dashboard_dates.rs) | Which date buttons show | `Choices` |

## Limits

- The System, Leaderboard and plugin tabs appear only while those features are on.
- Background materials are mostly a Windows feature. macOS offers frosted glass and Linux offers no material.
- Project figures come from the logs still on disk, while Trends can include totals kept after a log is gone, so the two can differ.

## More

Related: [Live Flow](live-flow.md), [Trends](trends.md), [Activity](activity.md), [Recap](recap.md), [Subscriptions](subscriptions.md), [Main window](main-window.md), [Limits](limits.md), [Projects](projects.md)

Test results: [WINDOWS_DASHBOARD.md](../WINDOWS_DASHBOARD.md)
