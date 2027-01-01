# History and date ranges

[All features](../README.md#what-gets-counted) · **Where:** the date tabs in every view, Settings → Main · **Systems:** Windows, macOS, Linux

## Summary

The app shows Today, other date ranges and All Time, with tokens and estimated cost. It keeps daily totals for up to 400 days on this computer, so usage stays counted even after a tool deletes its logs.

## Details

### Ranges

| Range | What it covers |
| --- | --- |
| Today, Yesterday | One local calendar day |
| This week | From the first day of the week through today |
| Last 7 days | Today and the six days before |
| This month | From the first of the month |
| Last 30 days | Today and the 29 days before |
| All time | Everything the scanner can find, plus saved usage of deleted logs |

The week starts on Monday while this computer hosts a Hub or is connected to one, so all devices cover the same days. Otherwise it follows the first display language of the system.

### Date tabs

| Setting | Choices | Default |
| --- | --- | --- |
| Usage range buttons | Three to six of the ranges, in your order | Day, Month, Total |
| Default usage range | This month, Yesterday, This week, Last 7 days, Last 30 days | This month |

With the standard three tabs, clicking the selected middle tab again opens a menu with the other ranges. The default usage range setting only applies to those three tabs.

### All Time and cost

All Time reads the logs without a date limit, so it can reach further back than the 400 saved days. Cost is an estimate in USD. Rows with no reliable price are counted as unpriced and left out of the cost, see [Model pricing](model-pricing.md). Today updates first, then the ranges that include today follow. Older days are read again on the collection schedule.

### Preserve deleted session usage

This switch in [Collection settings](collection.md) is on by default. With it on, a lower count from the scanner still replaces the saved one, but a session whose log disappears keeps its last counted usage. The app also saves each session's tokens, models, costs and project folder, so Today, This month, All time and Sessions stay whole. Such sessions are marked **Archived**. Turning the switch off uses only the logs that exist, and the saved files stay on disk.

Ranges of days such as Last 7 days leave out tools you stopped tracking. Today, This month and All time still include what they used before.

### What is saved, and where

| File | Content |
| --- | --- |
| `usage/history-v1-<id>/<date>.json` | One day of counts |
| `usage/history-v1-<id>/today.json` | The latest Today snapshot, to show at start |
| `usage/kept-sessions.json` | Usage of sessions, kept for deleted logs |

On Windows the folder is under `%LOCALAPPDATA%\TokenMonitorRust`. Each set of source folders and time zone has its own archive. These files hold counts, IDs and project paths, never prompts or replies. **Clear retained data** deletes them after you confirm. Usage still in the logs comes back with the next scan.

### Damaged or unreadable files

A damaged day file is renamed (for example `<date>.unreadable-1.json`) and rebuilt from the logs that still exist. Usage of deleted logs in that day is lost. If a day has no data at all it shows as unavailable, which is different from zero.

## How it works

```mermaid
flowchart LR
    Scan["Scanner reports"] --> Today["Today snapshot"]
    Scan --> Days["Earlier days<br/>on the trend interval"]
    Scan --> Life["Lifetime report"]
    Today --> Store["history Store"]
    Days --> Store
    Store --> Files["Day files"]
    Scan --> Kept["kept Archive"]
    Store --> Views["Date ranges and charts"]
    Life --> Views
    Kept --> Views
```

1. `Store::record` merges a snapshot into the saved day and writes it if something changed.
2. `Store::history` returns the recent days, starting early enough for the last 30 days and this month.
3. `usage::kept` adds the saved usage of sessions that no log has any more.
4. `scan_lifetime` asks the scanner for all time, with no date arguments.
5. `SessionRange::bounds` turns a range name into a first and last day.

### Code preview

From [`src/session_history.rs`](../../src/session_history.rs):

```rust
        Some(match self {
            Self::AllDates => return None,
            Self::Today => (today, today),
            Self::Yesterday => today
                .pred_opt()
                .map_or((NaiveDate::MAX, NaiveDate::MIN), |day| (day, day)),
            Self::ThisWeek => (week_start(today), today),
            Self::Last7Days => (ago(6), today),
            Self::ThisMonth => (month_start(today), today),
            Self::Last30Days => (ago(29), today),
        })
```

This is the single place that says which days each range covers.

From [`src/history.rs`](../../src/history.rs):

```rust
    fn prune(&self, through: NaiveDate) -> io::Result<()> {
        let Some(first) = through.checked_sub_days(Days::new(RETAIN_DAYS - 1)) else {
            return Ok(());
        };
```

Day files older than the retention window (400 days) are removed.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/history.rs`](../../src/history.rs) | Day files, retention and clearing | `Store` |
| [`src/usage/kept.rs`](../../src/usage/kept.rs) | Usage of deleted logs | `Archive` |
| [`src/calendar.rs`](../../src/calendar.rs) | Week start and activity calendar range | `week_start` |
| [`src/session_history.rs`](../../src/session_history.rs) | Range boundaries | `bounds` |
| [`src/windows/date_control.rs`](../../src/windows/date_control.rs) | The tab bar and range menu | `DateControl` |
| [`src/windows/home/date_tabs.rs`](../../src/windows/home/date_tabs.rs) | Editing the tabs | `edit` |
| [`src/windows/usage_query.rs`](../../src/windows/usage_query.rs) | Model totals per period for plugins | `Answer` |

## Limits

- Daily history stops at 400 days. All Time can go further only while the logs or saved session usage exist.
- Usage from the last minutes before a log is deleted can be missing.
- The saved-session file holds up to 32 MiB. Beyond that the oldest deleted sessions lose their separate days first.
- The terminal agent does not keep deleted usage.

## More

[Usage collection](collection.md), [Trends](trends.md), [Activity](activity.md), [Sessions](sessions.md), [Model pricing](model-pricing.md). Test results: [history](../WINDOWS_HISTORY.md), [All Time](../WINDOWS_ALL_TIME.md), [model trends](../WINDOWS_MODEL_TRENDS.md).
