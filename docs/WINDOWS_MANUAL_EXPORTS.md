# Manual usage exports on Windows

Open **Settings → Collection → Data export**. Choose a range, click **Manual export…**, and pick a folder. Files there with the same names are replaced. The button shows **Exported ✓** or **Export failed** for a moment.

![Current Data export controls showing 290 generated tokens.](assets/windows-settings-export.jpg)

[Original test capture](assets/windows-manual-exports.jpg)

## All ranges

**All ranges** is the default. It writes the same four files as Javis, with the same columns:

| File | Contents |
| --- | --- |
| `token-monitor-export.json` | Today, This Month and All Time in full, then each day and month with its tools and models |
| `token-monitor-snapshot.csv` | One row for each tool and model of the three ranges |
| `token-monitor-daily.csv` | One row for each day and tool of the last 370 days |
| `token-monitor-daily-models.csv` | One row for each day and model, with the kinds of tokens |

The button works once all three ranges are known. Model rows need the verified daily prices of the All Time report, so older days whose logs are gone only have their tools. Unlike Javis, a cost that is unknown stays empty, where his files say 0. The files leave out sessions. I ran a generated export through the Javis v0.114.0 exporter and got the same rows.

## One range

With a single range, the app writes one CSV and one JSON file, such as `token-monitor-today.csv` and `token-monitor-today.json`.

Both formats contain the same usage rows. The total and tool rows summarize the selected range. Model rows appear when the breakdown is available, and day rows show tokens by tool for bounded ranges. Estimated costs always use USD. A blank CSV cost or `null` in JSON means the estimate is unavailable. A zero can represent a free rate. The files use the original model IDs and contain aggregate usage with no session text or local paths.

CSV uses UTF-8 with a byte-order mark and opens in Excel. JSON includes a schema version and the selected range. All Time covers the available logs, so its date bounds are empty.

To keep both formats updated automatically, turn on **Auto-export to a folder** in the same place. [Windows scheduled exports](WINDOWS_SCHEDULED_EXPORTS.md)

## Devices

With a Hub, **Manual export devices** and **Auto-export devices** choose between **All devices** and **This computer**. A combined history omits a month if one of its devices has only part of that month. The export keeps its dated rows and separately verified period totals. Manual exports, new schedules and schedules saved before this setting start with **This computer**. For **All ranges** and other exports that need daily history from a connected Hub, enable [Hub history downloads](WINDOWS_HUB_DEVICES.md#usage-of-every-device) first.

The JSON files say how many `devices` are in them, and never name one. The CSV files keep their columns, so another program can still read them. While the Hub is away, the last known numbers count and the JSON has their time as `othersAsOf`. If another device didn’t send its usage or the daily history needed for the range, a manual export writes nothing and says so. A schedule waits, says why under its settings, and tries again.

## Compare with Javis

I saved real exports from both Windows apps using the same generated Codex and Claude Code logs and custom prices. Javis writes a set of files with several ranges. I compared the matching rows from those files with the individual Rust exports. [Javis export format](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/export.md)

| Range | Tokens in both apps | Estimated USD in both apps |
| --- | ---: | ---: |
| Today | 400 | $0.00300 |
| This Month | 660 | $0.00476 |
| All Time | 660 | $0.00476 |

Rust’s CSV and JSON agreed across all seven Home ranges. I checked the native **Save As** dialogs of that build with EUR selected on Home, and they produced matching This Month files. The folder picker has since replaced them. After deleting yesterday’s log, the month export kept all 660 tokens and omitted the unavailable cost. A failed save left an existing locked file intact, and retrying after unlocking it wrote the export. [Export replay output](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_exports_results.json)

```powershell
foreach ($engine in 'electron', 'rust') {
    uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_exports.py $engine `
        --output "$env:TEMP\windows-exports-$engine.json"
    if ($LASTEXITCODE -ne 0) { throw "$engine export replay failed" }
}
```

When the Javis dialog opens, select the temporary folder printed by the replay.

## Code cleanup

I reviewed the 22 Rust source files already in the build before adding exports. Home and exports now share the same range and pricing checks. Home layout, profile settings, and exports also share an atomic file writer. The existing Home layout tests and new export tests check the paths that use them.

## Large Windows replay

I repeated the 3,160-session fixture on Windows 11 build 26300 with the pinned Tokscale scanner. Both apps completed eight fresh launches, eight launches with saved profiles, and sixteen live updates. Today’s totals matched on every update. Rust also checked Yesterday, This Month, and Last 30 Days.

| Median | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today | 4.49 s | 3.39 s |
| Existing profile to Today | 1.71 s | 0.23 s |
| New turn to Today | 2.63 s | 1.94 s |
| Private memory, open | 772 MiB | 124 MiB |
| Private memory, hidden | 603 MiB | 125 MiB |

Open memory includes the entire app process tree with the Javis dashboard or Rust Home visible. The slowest live update took 2.657 s on Javis and 1.979 s on Rust. In the two 20-second hidden samples, Javis used 1.130 and 0.754 CPU-seconds per minute and Rust used 5.787 and 4.883. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_exports_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_exports_rust_results.json) · [Replay setup](../benchmarks/README.md#repeat-the-replay)
