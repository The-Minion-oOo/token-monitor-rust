# Windows activity calendar

Open **Overview** in the main window and choose **Activity** to see the last 370 local dates, including today. Each square represents a day. Brighter squares mean more tokens. Select a date to see its total and how much came from each tool.

The current streak counts consecutive days with recorded tokens through today. It shows zero when today has no usage. The longest streak covers the dates on the calendar. Activity checks the source logs when the tab is open and also reads the totals saved by earlier scans.

![Dashboard Activity with the calendar and the selected day’s totals.](assets/windows-final-activity.jpg)

[Earlier window capture](assets/windows-activity-calendar.jpg)

At wider window sizes the weeks fit on one row. At compact sizes the calendar wraps to two rows. [Windows visual pass](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_VISUAL_PASS.md)

## Compare with Javis

I ran the packaged Windows build of Javis v0.108.0 and the Rust app on the same generated local logs. Both showed the same Codex and Claude Code counts on every active day in the 370-day window. The fixture includes single-tool days, days with both tools, gaps, and activity just outside the window. Javis can calculate its summary over history beyond the displayed calendar. The Rust streaks apply to the displayed dates. [Javis history calculation](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/history.js)

| Fixture result | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Active days on the calendar | 181 | 181 |
| Current streak | 3 days | 3 days |
| Longest streak | 8 days | 8 days |
| Oldest displayed day · Codex | 1,120 | 1,120 |
| Oldest displayed day · Claude Code | 3,570 | 3,570 |

The screenshot shows the selected Dec 7, 2025 record with 4,690 tokens. I removed all 293 fixture logs and restarted Rust. The live Today view reached zero. The activity calendar still showed all 181 daily breakdowns and both streaks from the saved history. [Activity replay data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_activity_results.json)

```powershell
foreach ($engine in 'electron', 'rust') {
    uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_activity.py $engine `
        --output "$env:TEMP\activity-$engine.json"
    if ($LASTEXITCODE -ne 0) { throw "$engine activity replay failed" }
}
```

## Large Windows replay

On Dec 12 I repeated the 3,160-session benchmark on Windows 11 build 26300 with the pinned Tokscale scanner. Both apps completed eight fresh starts, eight starts with saved profiles, and sixteen live updates. All Today totals matched. The Rust run also checked Yesterday, This Month, and Last 30 Days. Activity stayed closed during this replay.

| Median | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today | 4.75 s | 3.33 s |
| Existing profile to Today | 1.86 s | 0.22 s |
| New turn to Today | 2.69 s | 1.92 s |
| Private memory, open | 845 MiB | 120 MiB |
| Private memory, hidden | 756 MiB | 125 MiB |

The open sample compares the Javis dashboard with the Rust Today window and includes child processes. In two 20-second hidden samples, Javis used 1.41 and 1.22 CPU-seconds per minute. Rust used 6.44 and 3.49. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_activity_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_activity_rust_results.json) · [Replay setup](../benchmarks/README.md#repeat-the-replay)
