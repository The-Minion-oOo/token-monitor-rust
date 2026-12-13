# Collection and retention on Windows

Open **Settings → Collection → Sources and export**. Choose Codex or Claude Code, paste the full path to an extra log folder, and click **Add folder**. Click **Save collection** to apply the change while Windows is running. Both tools still read their default locations. Each extra folder includes its subfolders.

![Current Collection section and source controls.](assets/windows-settings-collection.jpg)

[Original test capture](assets/windows-collection.jpg)

**Live watch** picks up file changes and also checks every five minutes. **Smart** checks for activity at ten-minute intervals and skips scans when its file watches report no changes. Choose **Every 5, 15, or 30 minutes** for timed collection. **Refresh** still works in every mode.

**Preserve deleted session usage** is on by default. The active archive keeps up to 400 calendar days of observed usage. Turning the switch off skips that archive, so the activity calendar and date ranges use counts from the available logs. The existing archive stays on disk and is available again when the switch is turned back on. Each set of source folders and time zone has its own archive. Switching folders leaves the previous set’s archive available if you switch back.

## Compare with Javis

I ran the packaged Javis v0.108.0 build and the Rust build with the same generated Codex and Claude Code logs. Even with the same Codex folder listed twice and its child folder listed separately, both apps counted each turn once. In the five-minute mode, a new turn stayed pending through a five-second observation and appeared after a manual refresh. Javis’s **Collect trend data** setting stayed on during the retention checks.

| Check | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Today with default sources | 350 tokens | 350 tokens |
| Today with the extra and overlapping folders | 700 tokens | 700 tokens |
| Today after a new turn and manual refresh | 840 tokens | 840 tokens |
| Yesterday’s calendar count after log deletion and restart, preservation on | 210 tokens | 210 tokens |
| Yesterday’s calendar count after restart, preservation off | 210 tokens | 0 tokens |
| Today after removing the extra folders | 350 tokens | 350 tokens |

I removed the extra Codex folder from Windows Settings with the Rust app open. The Hub went from 700 to 560 tokens and used the new 15-minute schedule for freshness. [Javis collection settings](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/configuration.md) · [Collection replay output](../benchmarks/windows_collection_results.json)

```powershell
foreach ($engine in 'electron', 'rust') {
    uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_collection.py $engine `
        --output "$env:TEMP\windows-collection-$engine.json"
    if ($LASTEXITCODE -ne 0) { throw "$engine collection replay failed" }
}
```

Run the same replay with `rust --smart` to check the ten-minute timer and the Hub’s freshness window.

## Large Windows replay

I repeated the 3,160-session fixture on Windows 11 build 26300 with the pinned Tokscale scanner and default collection settings. Both apps completed eight fresh launches, eight launches with saved profiles, and sixteen live updates. The Today totals matched on every update. Rust also checked Yesterday, This Month, and Last 30 Days.

| Median | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today | 4.48 s | 3.36 s |
| Existing profile to Today | 1.72 s | 0.23 s |
| New turn to Today | 2.63 s | 1.94 s |
| Private memory, open | 748 MiB | 122 MiB |
| Private memory, hidden | 597 MiB | 123 MiB |

Open memory includes the whole app process tree with the Javis dashboard or Rust Home visible. The slowest live update took 3.226 s on Javis and 2.016 s on Rust. In the two 20-second hidden samples, Javis used 1.127 and 1.177 CPU-seconds per minute and Rust used 6.116 and 6.955. [Javis run data](../benchmarks/windows_collection_electron_results.json) · [Rust run data](../benchmarks/windows_collection_rust_results.json) · [Replay setup](WINDOWS_PORTABLE_BENCHMARK.md#repeat-the-replay)
