# History from a Windows Hub

Open **Settings → Multi-device Sync**, connect to a Hub, and open **Hub history**. Enter the first and last dates and choose **Show Hub usage**. Both dates count. The view shows tokens, reported cost, and any tokens without a price. A coverage note appears when a device has missing or unverified dates.

The app and the headless agent send their daily rows when they share usage. The Hub combines the rows by calendar date. It keeps reported history from offline devices until they are removed. An omitted history field keeps the last report, and an explicit `null` clears it. If a device’s latest Today total differs from its retained daily row, the Hub marks that date as unverified until the device uploads updated history. When every contributing device supplies a complete compact calendar, the Hub can use those totals for older dates.

Use an authorized `GET /api/history` for combined history and `GET /api/devices` for each device’s rows. The Windows receiver filters the dates after fetching the history. The local Windows collector contributes the daily rows it has scanned and retained. The view lists the reported cost for those rows. Session details of a range come in pages through `/api/fixed-ranges`. [Paged usage ranges](WINDOWS_HUB_UPLOADS.md#paged-usage-ranges) [Javis history aggregation](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/history.js)

## Windows replay

I connected Windows to the Rust and Javis v0.108.0 Node Hubs with the same two generated producers and a local history fixture. Both Hubs returned the same results for each selected range.

| Check | Tokens | Reported cost | Complete range |
| --- | ---: | ---: | --- |
| First day | 240 | $0.40 | Yes |
| Last day | 362 | $0.60 | Yes |
| Both dates | 602 | $1.00 | Yes |
| Replace one device’s report | 606 | $1.05 | Yes |
| Clear the other device’s history | 579 | $0.35 | No |
| Restore that history | 606 | $1.05 | Yes |
| Remove that device | 579 | $0.35 | Yes |

I checked that the receiver loads the selected Hub’s history after a switch. The same range showed 665 tokens after switching from Javis to the updated Rust Hub. Both Hubs deny missing or wrong secrets. The Rust device response strips fixture text from the history rows. [Windows replay script](../benchmarks/windows_hub_history.py) · [Raw results](../benchmarks/windows_hub_history_results.json)

## Windows usage regression

I reran the 3,160-log Codex and Claude Code workload on Windows build 26300 with the Hub off. Both result files record the same Rust executable and pinned scanner. [Rust build commit](https://github.com/The-Minion-oOo/token-monitor-rust/commit/2ddbab5a867fe5ce3aa759209027fe45bf7b6334)

| Measurement | Result | Samples |
| --- | ---: | --- |
| Cold usage ready | 3,490.5 ms median | 2 starts |
| Warm usage ready | 234.5 ms median | 2 starts |
| Live usage update | 1,977.5 ms median | 4 edits |
| Dashboard private memory | 141.5 MiB | 5-second interval |
| Hidden private memory | 140.7 MiB | 5-second interval |
| Hidden CPU | 23.4 CPU seconds per minute | 5-second interval, extrapolated |

[Raw Windows benchmark](../benchmarks/windows_hub_history_legacy_rust_results.json) · [Benchmark runner](../benchmarks/windows_baseline.py)
