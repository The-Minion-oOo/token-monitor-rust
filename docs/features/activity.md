# Activity calendar

[All features](../README.md#dashboard) · **Where:** main window → Overview → Activity, and Dashboard window → Overview → 2D or 3D · **Systems:** Windows, macOS, Linux

## Summary

A calendar of how much you used your tools on each day, as colored squares or as a 3D skyline. It shows your streaks and lets you open any day. It needs no setup.

## Details

### Where you find it

| Place | What you get |
| --- | --- |
| Home, Activity section | A small heatmap with your active day count. Select a day to open the calendar on it |
| Main window → Overview → Activity | The calendar with streaks and the selected day's tools |
| Dashboard → Overview → 2D | A year of squares, colored by tokens or cost |
| Dashboard → Overview → 3D | The same days as towers you can turn |

### Main window calendar

It covers the last 370 days, today included. Brighter squares mean more tokens, compared with your busiest day. Three figures sit on top:

- **Current streak:** days in a row with tokens, ending today. It is zero when today has none.
- **Longest streak:** the longest run on the calendar.
- **Active days:** days with any tokens.

Select a square to see the date, total and each tool's share. A day with no saved record says "No recorded usage". Weeks fit on one row in a wide window and wrap to two in a narrow one.

### Dashboard 2D and 3D

Both show the last twelve months, starting on a Sunday. The Tokens and Cost buttons choose what the color and height mean. The card also shows the peak day. The 2D view shows the number of active days and the daily average.

Point at a day to see tokens, cost and top tool. Select it to open the drawer with its tools, and its models when the logs name them.

3D controls:

| Action | Mouse | Keyboard |
| --- | --- | --- |
| Turn | Drag | Arrow keys |
| Move | Scroll, or drag with the right or middle button | Shift and arrows |
| Zoom | Ctrl and scroll | Plus and minus |
| Reset | Double-click or **Reset view** | 0 |

**Heat** colors towers by amount. **Top tool** colors each tower by the tool with the most tokens that day.

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Dashboard stage | Live Flow, 3D, 2D | Live Flow |
| Dashboard measure | Tokens, Cost | Follows Home's heatmap color, which starts at Cost |
| Home: Heatmap color | Cost, Tokens | Cost |
| Home: Active days | All time, Last 12 months | All time |

The stage and measure of the Dashboard are saved in `dashboard-settings.json`. The 3D camera and Heat or Top tool are not.

### Missing data

The app reads your tool logs when the calendar opens and also uses daily totals saved by earlier scans, so a day stays visible after its log is deleted, see [History](history.md). If some saved days can't be read, a warning says older counts may be incomplete. Days without a price show "No pricing" in Cost.

## How it works

```mermaid
flowchart LR
  A["Tool logs"] --> B["ActivityReport<br/>daily history"]
  S["Saved daily totals"] --> B
  B --> C["ActivityView"]
  C --> D["Main calendar"]
  C --> E["Home heatmap"]
  C --> F["Frame for<br/>Dashboard stage"]
  F --> G["2D grid"]
  F --> H["3D skyline"]
```

1. The collector returns an `ActivityReport`, which `ActivityView::update` keeps.
2. `ActivityView::days` fills each date: today from the live count, older dates from saved history.
3. `ActivityView::ui` draws the main calendar, and `activity_streaks` counts the streaks.
4. The Dashboard builds an `activity_stage::Frame`, from this computer or from device histories.
5. `activity_stage::View::draw` draws the 2D grid or passes the frame to the skyline.

### Code preview

From [`src/windows/activity.rs`](../../src/windows/activity.rs):

```rust
pub(super) fn activity_streaks(days: &[ChartDay]) -> [usize; 2] {
    let (mut current, mut longest) = (0, 0);
    for day in days {
        if day.total().unwrap_or(0) > 0 {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    [current, longest]
}
```

A day with zero or no record breaks the streak.

From [`src/calendar.rs`](../../src/calendar.rs):

```rust
pub(crate) fn activity_start(through: NaiveDate) -> NaiveDate {
    through
        .checked_sub_days(Days::new(ACTIVITY_DAYS - 1))
        .unwrap_or(NaiveDate::MIN)
}
```

`ACTIVITY_DAYS` is 370, which sets how far back the calendar goes.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/activity.rs`](../../src/windows/activity.rs) | Main calendar and shared day data | `ActivityView` |
| [`src/windows/activity_home.rs`](../../src/windows/activity_home.rs) | Home heatmap and trend line | `HomeActivity` |
| [`src/windows/activity_stage.rs`](../../src/windows/activity_stage.rs) | Dashboard 2D grid and drawer | `Frame` |
| [`src/windows/activity_stage/skyline.rs`](../../src/windows/activity_stage/skyline.rs) | 3D view and camera | `Camera` |
| [`src/calendar.rs`](../../src/calendar.rs) | Date windows | `home_activity_start` |

## Limits

- Streaks count only the days shown on the calendar.
- The calendar can't go back further than about a year.
- The 3D view does not remember its camera.

## More

Related: [Dashboard](dashboard.md), [Home](home.md), [Trends](trends.md), [History](history.md), [Recap](recap.md)

Test results: [WINDOWS_ACTIVITY.md](../WINDOWS_ACTIVITY.md)
