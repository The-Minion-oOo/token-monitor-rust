# Exports

[All features](../README.md#what-gets-counted) · **Where:** Settings → Collection → Data export · **Systems:** Windows, macOS, Linux

## Summary

You can save your usage as CSV and JSON files, once or on a schedule. The automatic export is off until you turn it on and choose a folder. The files contain totals, never session text or local paths.

## Details

### Manual export

Choose a range, click **Manual export…** and pick a folder. Files with the same names there are replaced. The button shows **Exported** or **Export failed** for a moment. If the usage for the range is not ready, the card says it is unavailable.

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Auto-export to a folder | On, off | Off |
| Auto-export frequency | 30 seconds, 1, 5, 15, 30 or 60 minutes | Every minute |
| Auto-export range | All ranges, or one of Today, Yesterday, This week, Last 7 days, This month, Last 30 days, All time | All ranges |
| Manual export range | Same choices | All ranges |
| Auto-export devices, Manual export devices (with a Hub) | All devices, This computer | This computer |

The label beside the switch says **Not set** until there is a folder, then **● Active**. The schedule runs while the app is running, also in the tray, and continues after a restart.

### The files

| Range | Files |
| --- | --- |
| All ranges | `token-monitor-export.json`, `token-monitor-snapshot.csv`, `token-monitor-daily.csv`, `token-monitor-daily-models.csv` |
| One range | `token-monitor-<range>.csv` and `token-monitor-<range>.json` |

**All ranges** has Today, This month and All time, then days and months, in the same layout as Javis's export. A single range has a total row, tool rows, model rows where known and day rows for bounded ranges. Costs are in USD. An unknown cost stays empty in CSV and `null` in JSON, which is different from 0. CSV files are UTF-8 with a byte order mark so Excel opens them.

### Errors and devices

A scheduled export waits until the reports for its range are current. If nothing changed, the files are left alone. Either all files of an export are replaced or none, and a failed write is tried again at the next run.

With a Hub and **All devices**, the JSON files say how many devices are in them and never name one. If a device has not sent what the range needs, a manual export writes nothing and says so, and a schedule waits and tries again.

The schedule is saved in `export-schedule.json` in the app's data folder. The exported files stay in the folder you chose. The app sends them nowhere.

## How it works

```mermaid
flowchart LR
    Views["Current usage reports"] --> Build["UsageExport or Everything"]
    Devices["Other devices<br/>if chosen"] --> Build
    Manual["Manual export"] --> Build
    Timer["Schedule"] --> Build
    Build --> Worker["Background thread"]
    Worker --> Atomic["atomic_file"]
    Atomic --> Folder["Your folder"]
```

1. `export::Settings::ui` draws the card, and `check_schedule` is called while the schedule is on.
2. `Freshness::covers` makes sure the reports behind a range are current.
3. `UsageExport::new` builds one range, and `Everything::new` builds the four files of All ranges.
4. The files are written on a separate thread through `atomic_file`.

### Code preview

From [`src/windows/export.rs`](../../src/windows/export.rs):

```rust
    pub(super) fn covers(&self, period: Period) -> bool {
        self.snapshot
            && match period {
                Period::Today => self.recent,
                Period::Month => self.history && self.recent,
                Period::AllTime => self.lifetime,
                _ => self.history,
            }
    }
```

A schedule only writes a range when the reports that range is built from have arrived.

From [`src/windows/export.rs`](../../src/windows/export.rs):

```rust
    if text.trim_start().starts_with(['=', '+', '-', '@']) || text.starts_with(['\t', '\r', '\n']) {
        output.push('\'');
    }
```

Text that a spreadsheet could run as a formula gets an apostrophe in front.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/export.rs`](../../src/windows/export.rs) | The card, one-range files | `Settings` |
| [`src/windows/export/everything.rs`](../../src/windows/export/everything.rs) | The four All ranges files | `Everything` |
| [`src/windows/export/schedule.rs`](../../src/windows/export/schedule.rs) | Timer, folder and saved plan | `Schedule` |
| [`src/windows/atomic_file.rs`](../../src/windows/atomic_file.rs) | All-or-nothing writes | `write_all_if_changed` |

## Limits

- The files hold totals only, not sessions.
- Model rows in All ranges need verified daily prices, so older days whose logs are gone only have tools.
- Nothing is exported while the app is closed.

## More

[History](history.md), [Devices](devices.md), [Display currency](display-currency.md), [Import](import.md). Test results: [manual exports](../WINDOWS_MANUAL_EXPORTS.md), [scheduled exports](../WINDOWS_SCHEDULED_EXPORTS.md).
