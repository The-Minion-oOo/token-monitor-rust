# Trends

[All features](../README.md#dashboard) · **Where:** Dashboard window → Trends · **Systems:** Windows, macOS, Linux

## Summary

Trends shows tokens or estimated cost per day, split by tool or by model, as a chart with a table under it. It reaches back up to 370 days. The choices reset each time you open the Dashboard window.

## Details

### Toolbar

| Setting | Choices | Default |
| --- | --- | --- |
| Chart | Bars, K-line | Bars |
| Measure | Tokens, Cost | Tokens |
| Split | By tool, By model | By tool |
| Filter | All tools or all models, or any you tick | All |
| Range | 7 days, 30 days, 90 days, 1 year, All | 30 days |

The filter menu has a search box (**Search options**), **Clear selection** and **Done**. **All** starts at the first day with usage, at most 370 days back. On a narrow window the range names shorten to 7D, 30D, 90D and 1Y.

### Chart

**Bars** stacks each day by tool or model. The legend lists every series with its total and share, largest first. Select a legend row to isolate that series, and select it again to see all.

**K-line** groups several days into one candle, with the first and last value as the body and the lowest and highest as the wick. A candle is green when the group ends at or above where it started, red when below. The newest candle is always full, so the oldest can cover fewer days. Days without a price are left out in Cost.

Hover over a bar to see the day's counts.

### Daily Breakdown

The table lists 60 days per page, newest first: date, top tool or top model, tokens, cost and Delta. Delta is the change in tokens from the day before, as a percentage. Select a row to open that day in the drawer, split by tool or model.

### Cost and missing data

Costs are estimates. When only part of a day has a price, the cost starts with ≈ and shows the priced part. A day with no price at all shows a dash. Saved tokens without a reliable model name show as **Model unavailable** in the By model split. While data loads you see "Reading daily usage…".

With other devices selected in the header picker, Trends uses the daily history each device sends through the Hub, and notes when a device did not provide it.

### In the main window

The main window has its own small Trends view with a bar chart, active days, streak, active time and peak. Today shows the last seven days, This Month the days with usage, and the other ranges whole months. Select the chart to open the Dashboard window.

Trends saves no file of its own. It reads the usage history the app already keeps, see [History](history.md).

## How it works

```mermaid
flowchart LR
  A["Usage history<br/>and daily model reports"] --> B["TrayApp<br/>prepare_trends"]
  H["Device histories<br/>from the Hub"] --> C["scoped trends"]
  B --> D["Panel"]
  C --> D
  D --> E["Chart and legend"]
  D --> F["Daily ledger"]
  F -->|"select a day"| G["Drawer"]
```

1. The toolbar changes a `Query` (range, split, measure). `Query::detail` says what the collector must read.
2. `TrayApp::prepare_trends` picks the days, the day before the first one (for Delta) and the model report.
3. `Panel::new` ranks the series, builds the chart values and the table rows.
4. The panel is rebuilt only when its input, filter or look changed.
5. `candles` groups days for the K-line.

### Code preview

From [`src/windows/dashboard_trends.rs`](../../src/windows/dashboard_trends.rs):

```rust
impl ExtendedRange {
    pub(super) fn days(self) -> u64 {
        match self {
            Self::Last90 => 90,
            Self::Last365 => 365,
            Self::All => 370,
        }
    }
}
```

The longest range is 370 days, the same length as the activity calendar.

From [`src/windows/dashboard_day.rs`](../../src/windows/dashboard_day.rs):

```rust
/// `None` when none of the tokens have a price.
pub(super) fn priced(usage: &TrendAmount) -> Option<f64> {
    (usage.unpriced == 0 || usage.usd > 0.0).then_some(usage.usd)
}
```

This decides between showing a cost and showing a dash.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/dashboard_trends.rs`](../../src/windows/dashboard_trends.rs) | State, query, frames | `Query` |
| [`src/windows/dashboard_trends/toolbar.rs`](../../src/windows/dashboard_trends/toolbar.rs) | Buttons and filter menu | `show` |
| [`src/windows/dashboard_trends/panel.rs`](../../src/windows/dashboard_trends/panel.rs) | Chart, legend, daily table | `Panel` |
| [`src/windows/dashboard_trends/scoped.rs`](../../src/windows/dashboard_trends/scoped.rs) | Days from several devices | `LocalDays` |
| [`src/windows/dashboard_day.rs`](../../src/windows/dashboard_day.rs) | One day in the drawer | `DayDetail` |
| [`src/windows/trends.rs`](../../src/windows/trends.rs) | Trends view in the main window | `trends_ui` |

## Limits

- The Dashboard's Trends has no week, month or yesterday range. Use Home or the Overview tab for those.
- The chart and filter choices are not saved.
- Model names are missing for some saved usage, which is shown as Model unavailable.

## More

Related: [Dashboard](dashboard.md), [Activity](activity.md), [History](history.md), [Model pricing](model-pricing.md), [Display currency](display-currency.md)

Test results: [WINDOWS_MODEL_TRENDS.md](../WINDOWS_MODEL_TRENDS.md) and [WINDOWS_DASHBOARD.md](../WINDOWS_DASHBOARD.md)
