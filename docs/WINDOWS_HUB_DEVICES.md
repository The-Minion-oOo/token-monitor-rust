# Devices and usage in the Windows Hub

Open **Settings → Multi-device Sync**. **Devices** lists the devices on the Hub this PC hosts or connects to, with the number online. This device comes first, then online devices by their last sync, then offline ones. Each row shows the name, system, app version and last sync. Point at the name to see its ID and Today usage. Device IDs keep two machines with the same name separate.

Choose **Remove** on an offline device, then **Confirm removal** within three seconds. The combined total updates when the Hub removes that device. Its old upload revision receives `409`. The Hub still accepts full snapshots from producers with the shared secret, including uploads still in flight. The built-in Windows collector stays on the device list.

A stale device’s current usage still contributes until its reported period ends. The Hub uses the producer’s period end time when supplied and falls back to the UTC date of the report for older producers. A quota-only update preserves the previous usage and its period. Usage history and project aggregation have their own checklist steps. [Javis device aggregation](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/usage.js)

## Windows replay

I checked the Windows receiver, the authenticated device and stats routes, and the health device count against the Rust and Javis v0.108.0 Hubs. The v4 subscriber and the receiver’s default stream followed the same Today totals on both Hubs.

| Step | Today tokens | Devices |
| --- | ---: | ---: |
| Local fixture | 350 | 1 |
| First producer | 450 | 2 |
| Second producer with the same name | 490 | 3 |
| First producer reports 110 tokens | 500 | 3 |
| Quota-only update | 500 | 3 |
| Remove the first producer from the Windows receiver | 390 | 2 |
| First producer returns with a full snapshot | 510 | 3 |

I checked that the removed device’s old revision received `409` before the full snapshot returned it to the list. Both Hubs kept the legacy producer’s 40 tokens, including 13 output tokens and 27 unclassified tokens, and its $0.01 reported cost. The Javis fixed-clock replay and the Rust clock tests exercise the 40-minute stale threshold and the end of Today and This Month. Rust omits an expired period when no devices have current data for it. [Windows replay script](../benchmarks/windows_multi_device_hub.py) · [Raw results](../benchmarks/windows_multi_device_hub_results.json)

## Windows usage regression

I reran the 3,160-log Codex and Claude Code workload on Windows build 26300 with the Hub off. Both result files record the same Rust executable and pinned scanner. [Rust build commit](https://github.com/The-Minion-oOo/token-monitor-rust/commit/7552368a838b78a5df1f136e4d8b07b86952a366)

| Measurement | Result | Samples |
| --- | ---: | --- |
| Cold usage ready | 3,607 ms median | 2 starts |
| Warm usage ready | 233 ms median | 2 starts |
| Live usage update | 2,028 ms median | 4 edits |
| Dashboard private memory | 139.8 MiB | 5-second interval |
| Hidden private memory | 142.3 MiB | 5-second interval |
| Hidden CPU | 26.7 CPU seconds per minute | 5-second interval, extrapolated |

[Raw Windows benchmark](../benchmarks/windows_multi_device_hub_legacy_rust_results.json) · [Benchmark runner](../benchmarks/windows_baseline.py)
