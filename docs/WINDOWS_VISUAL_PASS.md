# Windows visual pass

[Latest screenshots and replay](WINDOWS_FINAL_VISUAL.md)

I compared Windows Home and Dashboard with Javis v0.108.0 before changing their layout. Both apps ran side by side with 900 × 700 content areas at 100% Windows scaling and the same generated usage. Rust’s native title bar remains visible in the window captures. I checked light and dark themes, and also checked compact Rust Home at 430 × 580 with the largest text setting.

| Screen | What I compared | What changed in Rust |
| --- | --- | --- |
| Home | Today totals, cost, section density, navigation and date filters | Common dates are at the top right. The summary puts the token total above the estimate. Model and session rows use separators, and the Home menu and settings stay at the bottom. |
| Trends | Date ranges, tool and model breakdowns, chart labels and hover details | Trends puts the chart first and uses the same cyan and orange tool colors as Javis. Date ticks and a token scale label the chart. Daily details still shows the exact counts. |
| Projects | The workspace breakdown and date filter | The date filter has a label and the search remains next to the project list. |
| Activity | Days with usage, streaks, and the date grid | The calendar uses square cells where space allows, with one row of weeks at wide sizes and two at compact sizes. |

Both Home views showed 490 tokens and $0.0042 in the visual fixture. Both apps showed 25 active days and a four-day current streak. The model replay matched every daily model total across the tested ranges, including 51,520 tokens over the last 30 days. The compact Home capture shows a live Codex reading of 20 tok/s and 4,200 tok/min. [Focused results and screenshot checksums](../benchmarks/windows_visual_pass_results.json)

![Windows Home in dark mode.](assets/windows-home.jpg)

[Home in light mode](assets/windows-home-light.jpg) · [Trends by tool](assets/windows-trends.jpg) · [Trends by model](assets/windows-model-trends.jpg) · [Projects](assets/windows-projects.jpg) · [Activity](assets/windows-activity-calendar.jpg) · [Compact Home with a live token rate](assets/windows-live-rate.jpg)

The goal is to match the reference UI on Windows. There are still visible differences after this pass. Rust keeps its native title bar, opens Codex limits from the Home menu, and has dedicated Projects and Activity tabs. The [parity checklist](PARITY_CHECKLIST.md#windows-visual-parity-open) tracks the final comparison.

## Large Windows replay

I ran the same 3,160-session fixture on Windows build 26300 with the same Tokscale binary in both apps. Each app ran eight fresh starts, eight existing-profile starts, and two live runs of eight turns. All 16 Today totals matched. Rust also checked the Yesterday, This Month, and Last 30 Days totals.

| Measure per app | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today, median of 8 | 4.70 s | 3.34 s |
| Existing profile to Today, median of 8 | 1.92 s | 0.23 s |
| New turn to Today, median of 16 | 2.71 s | 1.95 s |
| Fresh profile to history, median of 8 | — | 10.24 s |
| Existing profile to history, median of 8 | — | 0.22 s |
| Private memory, open, median of 2 runs | 766 MiB | 131 MiB |
| Private memory, hidden, median of 2 runs | 630 MiB | 133 MiB |
| Open CPU, both 20-second samples | 0.517 / 0.471 CPU-s/min | 0.000 / 0.000 CPU-s/min |
| Hidden CPU, both 20-second samples | 0.801 / 0.657 CPU-s/min | 3.800 / 4.986 CPU-s/min |

Today readiness uses visible Today text in Javis and the corresponding render event in Rust. The live and open-window measurements use Javis Dashboard and Rust Home. Private memory includes the app and its child processes. The CPU rows show the two 20-second samples, expressed in CPU-seconds per minute. [Javis run data](../benchmarks/windows_visual_pass_electron_results.json) · [Rust run data](../benchmarks/windows_visual_pass_rust_results.json) · [Replay setup](WINDOWS_PORTABLE_BENCHMARK.md#repeat-the-replay)

In the previous Rust replay, the fresh-start median was 3.70 s, and open-window private memory was 122 MiB. This run measured 3.34 s and 131 MiB. These are separate runs of the same fixture. [Previous Rust run](../benchmarks/windows_codex_limits_rust_results.json)
