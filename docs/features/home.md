# Home

[All features](../README.md#main-window) · **Where:** Home, the first view of the main window · **Systems:** Windows, macOS, Linux

## Summary

Home shows the total tokens and cost for a date range, with a stack of sections below it: limits, models, running sessions, activity and more. You choose which sections appear and in what order. A new profile starts with Tools and Devices hidden.

## Details

### Title row and total

The title row holds the date buttons. By default they are Today, one middle range (This Month) and All Time. Select the active middle button for Yesterday, This Week, Last 7 Days, This Month or Last 30 Days. The exact total and its cost stay above every section. **Open with the last page and date range** decides whether the app comes back where it was. When it is off, **Range at start** sets the first range.

The footer has the view switcher (the view's name goes to the next view, the arrow opens the list), Settings and Refresh. While the app has no price list for the usage, a **Get prices** button appears under the total.

### Sections

| Section | What it shows | Selecting it opens |
| --- | --- | --- |
| Limits | A meter for each current limit window of the providers that are on | [Limits](limits.md) |
| Tools | The tools with the most tokens, with each one's share | [Tools and Models](tools-and-models.md) |
| Models | The same for models, with costs | Models |
| Sessions | Running, waiting and recent sessions | [Session details](session-details.md) or [Sessions](sessions.md) |
| Devices | Each device's tokens and share; an offline one is dimmed | [Devices](devices.md) |
| Activity | A calendar of the current month and the 11 before it | Dashboard Activity |
| Trends | Up to 45 days that had usage, plus today | Trends |
| Subscriptions | Payments of the next 30 days; only when something is saved | [Subscriptions](subscriptions.md) |
| System | The computer's recent load; only while the system monitor is on | [System monitor](system-monitor.md) |

A view opened from Home gets a way back. If every section is off, Home says it is empty and offers **Customize Home**.

### Settings

The section options are under **Settings → Main**, in the list of views, on the Home row. **Open with the last page and date range**, **Range at start** and **Usage range buttons** are under **Stats & currency** on the same page. Every change is saved at once.

| Setting | Choices | Default |
| --- | --- | --- |
| Section switches and order | Drag, or use the handle with the keyboard | Limits, Models, Sessions, Activity, Trends and Subscriptions on |
| Limit display | Default, Text, Progress bars | Default |
| Highlight low limits | On, off | Off |
| Accounts shown | 1 to 12 | 3 |
| Tool, model and session rows | 1 to 50 | 5 |
| Device rows | 1 to 50 | 4 |
| Session display | Compact, Detailed | Compact |
| Heatmap color | Cost, Tokens | Cost |
| Active days range | All time, Last 12 months | All time |
| Trend tooltip tokens | Compact, Exact | Compact |
| Vendor colours on Home | On, off | Off |
| Open with the last page and date range | On, off | On for a new profile, off for an older one |
| Range at start (shown when the switch above is off) | Today, Yesterday, This Week, Last 7 Days, This Month, Last 30 Days, All Time | Today |
| Usage range buttons | 3 to 6 ranges in your own order | Today, middle range, All Time |

Running and waiting sessions are always shown, even beyond the session row count. **Reset order** restores the first order and keeps hidden sections hidden.

### Yearly recap card

From 15 December to the end of January the app can offer a recap of the year once there are enough active days. A small dialog asks first. **Later** puts a card at the top of Home. See [Recap](recap.md).

### What is saved

The layout is kept in `home-layout.json` in the app's data folder. If that file can't be read, Home uses the defaults and Settings says so. Showing Home sends nothing by itself. Price lists are downloaded only when price updates are on.

## How it works

```mermaid
flowchart LR
  A["Collector snapshot"] --> B["Usage of all devices<br/>all_usage"]
  C["home-layout.json"] --> D["home::Settings::sections"]
  B --> E["Home page<br/>in windows.rs"]
  D --> E
  E --> F["Section renderers<br/>home/ and compact limits"]
  F --> G["Click opens a view"]
```

1. `home::Settings::open` in `src/windows/home.rs` reads the layout. Files from older versions are upgraded by `place_sessions` and `place_later`.
2. The Home page code in `src/windows.rs` takes the usage for the chosen period with this computer and the other devices of a Hub added up.
3. It walks `sections()` in order and draws each one. Model, tool and session rows come from the modules in `src/windows/home/`.
4. A click sets the view to open and remembers that it came from Home.
5. The app asks the collector only for what is visible: session rows and activity history are read when their sections are shown.

### Code preview

From [`src/windows/home.rs`](../../src/windows/home.rs):

```rust
    pub(super) fn sections(&self) -> impl Iterator<Item = Section> + use<> {
        let monitor = self.monitor;
        let sections = self.saved.visible();
        sections.filter(move |section| *section != Section::System || monitor)
    }
```

Only sections that are switched on are drawn, and System only while the monitor is on.

From [`src/windows/home.rs`](../../src/windows/home.rs):

```rust
/// Javis starts without Tools and Devices too.
const DEFAULT_HIDDEN: [bool; ORDER.len()] =
    [false, true, false, false, true, false, false, false, true];
```

A new profile hides Tools, Devices and System, which are at those places in the default order.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/home.rs`](../../src/windows/home.rs) | Layout, section options and their settings page | `Settings` |
| [`src/windows/home/date_tabs.rs`](../../src/windows/home/date_tabs.rs) | Which date buttons the title row has | `visible_range` |
| [`src/windows/home/session_rows.rs`](../../src/windows/home/session_rows.rs) | Running and recent session rows | `show` |
| [`src/windows/home/tool_rows.rs`](../../src/windows/home/tool_rows.rs) | Tool ranking | `ranked` |
| [`src/windows/activity_home.rs`](../../src/windows/activity_home.rs) | Activity calendar and trend line | `HomeActivity` |
| [`src/windows/page_header.rs`](../../src/windows/page_header.rs) | Title row, total, cost and way back | `Headline` |
| [`src/windows/workspace_views.rs`](../../src/windows/workspace_views.rs) | Order and visibility of the views | `Layout` |

## Limits

- Model breakdowns are available for a range only while the logs of its days can still be read.
- The activity calendar scrolls sideways; it covers the current month and the 11 before it.
- Changing the range on Home never changes **Range at start**.

## More

[Tools and Models](tools-and-models.md) · [Sessions](sessions.md) · [Limits](limits.md) · [Devices](devices.md) · [Activity](activity.md) · [Trends](trends.md) · [Main window](main-window.md) · Test results: [Home](../WINDOWS_HOME.md)
