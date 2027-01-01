# Windows model trends and weekly ranges

Choose **Dashboard** at the end of the view menu. In the window that opens, go to **Trends** and choose **By model** to see which models contributed to each daily bar. The legend lists every model with its total and share, largest first. Hover over a day to read its model counts. Saved tokens without a reliable model breakdown appear as **Model unavailable**. When you filter by model, each day adds up the models you chose.

![Dashboard Trends by model on the current two-session fixture.](assets/windows-final-model-trends.jpg)

[Earlier window capture](assets/windows-model-trends.jpg)

The screenshot uses the 30-day fixture from the [Windows visual pass](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_VISUAL_PASS.md). The weekly and rollover checks below use the original model-trend replay.

**This Week** runs through today on the local calendar and starts on the same day in every view. It starts on Monday while this computer hosts a Hub or is connected to one, so all devices cover the same days. Otherwise it follows the first display language in Windows, for example Sunday for English (United States) and Monday for English (United Kingdom). **Last 7 Days** always includes today and the six preceding dates. Both ranges are available on Home and in the Home default range settings. The Dashboard window's Trends has 7 days but no week range.

## Compare with Javis

I ran the packaged Windows build of Javis v0.108.0 and the Rust build on the same generated logs. Both matched every daily total for the four fixture models over these ranges. I also opened both weekly ranges on Rust Home and checked the week by tool and by model in the dashboard. [Javis fixed ranges](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/renderer/fixedPeriodRanges.js)

| Fixture range | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| This Week | 11,970 | 11,970 |
| Last 7 Days | 11,970 | 11,970 |
| Last 30 Days | 51,520 | 51,520 |

The fixture ran on Saturday, Dec 12, so This Week and Last 7 Days covered the same dates. A separate rollover test checks Saturday Dec 30, Sunday Dec 31, and Monday Jan 1. Rust and Javis in English both started a new week on Sunday and kept that start date into Monday. The Rust test also checks that Saturday stays in Last 7 Days after the week resets. [Model and rollover results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_model_trends_results.json)

```powershell
foreach ($engine in 'electron', 'rust') {
    uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_model_trends.py $engine `
        --output "$env:TEMP\model-trends-$engine.json"
    if ($LASTEXITCODE -ne 0) { throw "$engine model trends replay failed" }
}
```

## Large Windows replay

I repeated the 3,160-session benchmark on Windows 11 build 26300 with the pinned Tokscale scanner. Both apps completed eight fresh starts, eight starts with saved profiles, and sixteen live updates. All Today totals matched the fixture. The Rust run also checked Yesterday, This Month, and Last 30 Days. The Rust model chart stayed closed during this replay.

| Median | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today | 4.73 s | 3.38 s |
| Existing profile to Today | 1.97 s | 0.23 s |
| New turn to Today | 2.71 s | 1.98 s |
| Private memory, open | 758 MiB | 121 MiB |
| Private memory, hidden | 606 MiB | 124 MiB |

The open sample compares the Javis dashboard with Rust Home and includes child processes. In two 20-second hidden samples, Javis used 0.75 and 1.60 CPU-seconds per minute. Rust used 6.11 and 5.09. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_model_trends_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_model_trends_rust_results.json) · [Replay setup](../benchmarks/README.md#repeat-the-replay)
