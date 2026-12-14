# Windows Home

![Windows Home with quota windows, model shares, and current and recent sessions.](assets/windows-home-rows/rust-home-rows.jpg)

[Home header comparison](assets/windows-matched/home-rust-after.jpg) · [Previous visual pass](assets/windows-final-home.jpg) · [Original window capture](assets/windows-home.jpg)

Home puts **Day**, **Month**, and **Total** in the title row. Use the chevron for more ranges. The **Home** menu at the bottom opens **Dashboard**, **Sessions**, and **Codex limits**, and includes the usage and price refresh actions. The limits panel shows the remaining percentage and reset countdown for each current Codex window from local logs. Select the panel to open **Codex Limits**. The calendar opens Dashboard Activity, and the chart labels dates and token counts. [Home limits comparison](WINDOWS_MATCHED_PARITY.md#home-limits-panel)

Select **Models** to open the model breakdown and costs for the selected usage range. Select a session on Home to open its details. Local Codex and Claude activity labels come from their transcripts. [Home rows comparison](WINDOWS_MATCHED_PARITY.md#home-model-and-session-rows)

Open **Settings → Main** to choose the default usage range and which sections appear. Use **Up** and **Down** to change their order, then select **Save layout**. The tray’s **Open Home** command opens the saved range. Switching ranges on Home is temporary.

![Current Home controls under Main.](assets/windows-final-main-settings.jpg)

[Earlier window capture](assets/windows-settings-main.jpg)

[Original test capture](assets/windows-home-settings.jpg)

The usage summary, model breakdown, and trends are enabled on a fresh profile. The activity calendar is optional. Model breakdowns are available for Today, This Month, and All Time. Trends shows the selected date range, with a seven-day chart on Today and All Time. The activity calendar covers the last 370 days.

## Compare with Javis

I set the order and visibility in a separate profile of Javis v0.108.0 and restarted it. Its Home sections came back in the saved order. The range setting changed the middle tab to Last 30 Days, and the app reopened on the previously viewed Today range. Javis puts its chart and heatmap in one Activity section. [Javis settings](https://github.com/Javis603/token-monitor/blob/v0.108.0/README.md#settings)

In Rust I put Usage trends first, hid Model breakdown, enabled Activity calendar, and saved Last 30 Days as the default. I switched to Today, quit, and started the app again. Home opened on Last 30 Days with the saved sections. Both apps showed 38,780 tokens for that range on the same generated logs. [Activity fixture](../benchmarks/windows_activity.py)

## Large Windows replay

I repeated the 3,160-session benchmark on Windows 11 build 26300 using fresh profiles and the pinned Tokscale scanner. Rust used its default Home layout. Both apps completed eight fresh starts, eight starts with saved profiles, and sixteen live updates. All Today totals matched the fixture. The Rust replay also checked Yesterday, This Month, and Last 30 Days.

| Median | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today | 4.68 s | 3.41 s |
| Existing profile to Today | 1.95 s | 0.24 s |
| New turn to Today | 2.69 s | 1.97 s |
| Private memory, open | 736 MiB | 123 MiB |
| Private memory, hidden | 598 MiB | 125 MiB |

The open sample compares the Javis dashboard and Rust Home, including child processes. In two 20-second hidden samples, Javis used 1.36 and 0.75 CPU-seconds per minute. Rust used 5.83 and 6.54. [Javis run data](../benchmarks/windows_home_electron_results.json) · [Rust run data](../benchmarks/windows_home_rust_results.json) · [Replay setup](WINDOWS_PORTABLE_BENCHMARK.md#repeat-the-replay)
