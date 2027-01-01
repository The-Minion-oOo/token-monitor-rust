# Live token rate on Windows

Turn on **Show live token rate** in **Settings → Appearance** to see the latest rate in the middle of the footer. It covers the tracked tools on this device when Tokscale reports how long a reply took, and starts hidden on new and existing profiles. With a Hub it also includes your other devices, unless you turn off **Include other devices in the live rate**.

Click the rate to switch between output tokens per second (tok/s) and all tokens per minute (TPM). The same choice applies to the average beside the Σ mark in the title bar, which appears under the pointer or with keyboard focus and covers the range on screen. Enter and Space switch it too. The unit is saved as `rateUnit` in `home-layout.json`, next to the switch.

Move the pointer over the rate, or reach it with Tab, to open its card. The card has both units, the readings of the last five minutes in the order they arrived, and the rate of each model. With other devices included, the models stand under the name of their device. A device shows its models only when it sends the times of each model, as Token Monitor does. Escape closes it. The rate makes room for the Refresh button, for the project breakdown and while Settings is open.

![Compact Windows Home with the live rate card open above the footer, showing 8 tok/s and 1.6K TPM for claude-sonnet-4-6.](assets/windows-live-rate-card.jpg)

The rate uses the tokens and duration recorded together in Tokscale's current-day report. It includes Codex reasoning in output. When several models report new usage, their latest samples are combined using the reported durations. Each sample expires after eight seconds. The last reading then stays up for three minutes, dimmed and marked Idle. Usage without matching timing still appears in the normal totals.

Turning the setting on refreshes Today to establish a baseline. After that, the rate uses the regular Today scans. The rate stays on this computer and is recomputed from fresh reports after restart.

The Dashboard's velocity card uses the same samples, so its total matches Home. Its figure and unit follow the same choice. It keeps up to 60 readings from the last five minutes in memory and shows a rate for each model. The history gets a point only when new timed usage arrives.

## Compare with Javis

I ran the packaged Javis v0.108.0 build and the Rust build against the same timed Codex and Claude Code logs. On the first launch, both started idle, showed the same readings, and went idle again after about eight seconds. Repeating the Codex record did not extend the active reading.

| Fixture | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Codex output | 20 tok/s | 20 tok/s |
| Codex total | 4,200 tok/min | 4,200 tok/min |
| Claude Code output | 15 tok/s | 15 tok/s |
| Claude Code total | 3,150 tok/min | 3,150 tok/min |

I reopened both apps without writing any new logs. Rust stayed idle through the first fresh scan. Javis briefly published about 16.67 tok/s and 3,500 tok/min from the existing records, then settled back to idle.

[Javis live rate calculation](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/renderer/tokenRatePresentation.js) · [Timed replay output](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_live_rate_results.json)

```powershell
foreach ($engine in 'electron', 'rust') {
    uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_live_rate.py $engine `
        --output "$env:TEMP\live-rate-$engine.json"
    if ($LASTEXITCODE -ne 0) { throw "$engine live rate replay failed" }
}
```

## Large Windows replay

I repeated the 3,160-session benchmark on Windows 11 build 26300 with the same pinned Tokscale scanner. Both apps completed eight fresh starts, eight starts with saved profiles, and sixteen live updates. All Today totals matched. Rust also checked Yesterday, This Month, and Last 30 Days. The live rate was off in both apps for this standard replay.

| Median | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today | 4.82 s | 3.37 s |
| Existing profile to Today | 1.94 s | 0.23 s |
| New turn to Today | 2.73 s | 1.98 s |
| Private memory, open | 758 MiB | 124 MiB |
| Private memory, hidden | 631 MiB | 125 MiB |

Open memory includes child processes with the Javis dashboard or Rust Home visible. The slowest update took 2.78 s on Javis and 2.30 s on Rust. Javis used 0.99 and 0.89 CPU-seconds per minute in the two 20-second hidden samples. Rust used 6.65 and 6.21. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_live_rate_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_live_rate_rust_results.json) · [Replay setup](../benchmarks/README.md#repeat-the-replay)
