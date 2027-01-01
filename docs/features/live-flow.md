# Live Flow

[All features](../README.md#dashboard) · **Where:** Dashboard window → Overview → Live Flow · **Systems:** Windows, macOS, Linux

## Summary

Live Flow draws your usage as a map from this computer to your workspaces and then to your sessions. Links to work that is active right now light up and move. It is the default view of the stage on the Overview tab.

## Details

### What the columns mean

| Column | With session details | Without session details |
| --- | --- | --- |
| Left | This computer, or each device | This computer, or each device |
| Middle | Workspaces | Tools |
| Right | Sessions and groups | Models |

Session details are missing when the logs of the chosen dates don't name sessions and workspaces. Then the map falls back to tools and models, and usage with no known model gets its own card, **Model unavailable**.

Each card shows tokens and cost. A workspace card has a bar split by tool, and shows how many of its sessions are active. Active workspaces come first, then the largest.

### Pointing and selecting

Point at a card to light up its route and dim the rest. Select a card to open its details in the drawer. Cards that don't fit fold into one: select it to show more idle sessions, or to jump to the session list below. A button under the map opens and closes the full view. Subagents hang under the session that started them, and finished ones fold first when space runs out.

### Motion

Links move only for active work, and only while the Dashboard window has focus. The light also respects the system setting that turns off animations. With **Synchronized** all workspaces pulse together. With **Staggered** each active workspace has its own offset.

| Setting (Dashboard settings) | Choices | Default |
| --- | --- | --- |
| Live Flow animation | Synchronized, Staggered | Synchronized |
| Live Flow hover details | On, Off | On |

The stage has three buttons: Live Flow, 3D and 2D. The other two are the [activity calendar](activity.md). The choice is saved.

### Dates and devices

Live Flow follows the date buttons. Active marks show on every range except YDAY. With All devices chosen, each device gets a card on the left. With nothing known yet you see "Waiting for live device activity". A day with zero usage still shows the empty columns.

The map reads local data and what other devices already sent to your [Hub](connect-to-a-hub.md). It saves nothing of its own.

## How it works

```mermaid
flowchart LR
  A["WorkReport<br/>sessions and projects"] --> B["Rows<br/>matched with live activity"]
  B --> C["Graph::sessions"]
  F["Attribution frame<br/>tools and models"] --> D["Graph::tools"]
  C --> E["shown<br/>what fits"]
  D --> E
  E --> G["Scene<br/>cards and links"]
  G -->|"click"| H["Drawer or list"]
```

1. `dashboard_work::Rows::update` matches the work report with the live sessions and counts the active rows.
2. `View::draw` in `dashboard_flow.rs` builds `Graph::sessions` when there are session routes, otherwise `Graph::tools`. It keeps the graph until the data, language or devices change.
3. `shown::shown` picks which cards fit and folds the rest.
4. `Scene::draw` in `frame.rs` places the cards and draws the curves. A link's light moves only when the window has focus.
5. A click returns an action: open details, unfold more, or show the session list.

The middle column holds at most 32 cards and the right column 40.

### Code preview

From [`src/windows/dashboard_flow.rs`](../../src/windows/dashboard_flow.rs):

```rust
pub(super) fn has_session_routes(work: &WorkReport) -> bool {
    !work.sessions.is_empty()
        && work
            .projects
            .rows
            .iter()
            .any(|project| project.session_count() > 0)
}

pub(super) fn shows_current_activity(period: super::Period) -> bool {
    period != super::Period::Yesterday
}
```

The first rule picks the session map over the tool map, and the second leaves Yesterday without live marks.

From [`src/windows/dashboard_flow/frame.rs`](../../src/windows/dashboard_flow/frame.rs):

```rust
        // Even ten steps a second cost more than 1% of a core, so the links rest behind other
        // windows.
        let animate = animate && ui.input(|input| input.focused);
```

The links stop moving while another window has focus.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/dashboard_flow.rs`](../../src/windows/dashboard_flow.rs) | State, settings, graph cache, hover | `View` |
| [`src/windows/dashboard_flow/graph.rs`](../../src/windows/dashboard_flow/graph.rs) | Builds nodes and links | `Graph` |
| [`src/windows/dashboard_flow/shown.rs`](../../src/windows/dashboard_flow/shown.rs) | What fits and what folds | `shown` |
| [`src/windows/dashboard_flow/frame.rs`](../../src/windows/dashboard_flow/frame.rs) | Layout, curves, motion | `Scene` |
| [`src/windows/dashboard_flow/cards.rs`](../../src/windows/dashboard_flow/cards.rs) | The cards and hover details | `details` |
| [`src/windows/dashboard_work.rs`](../../src/windows/dashboard_work.rs) | Rows shared with the session list | `Rows` |
| [`src/windows/dashboard_attribution.rs`](../../src/windows/dashboard_attribution.rs) | Tool and model totals | `Frame` |

## Limits

- A session whose workspace can't be told apart for the chosen dates is not marked active on any one workspace.
- Only the largest workspaces and models fit. The rest are reached through the session list.
- Yesterday has no live marks.

## More

Related: [Dashboard](dashboard.md), [Activity](activity.md), [Sessions](sessions.md), [Projects](projects.md), [Live rate](live-rate.md), [Devices](devices.md)

Test results: [WINDOWS_DASHBOARD.md](../WINDOWS_DASHBOARD.md)
