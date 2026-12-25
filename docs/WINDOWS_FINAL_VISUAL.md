# Final Windows visual comparison

I compared the Rust and Javis v0.108.0 windows at 900 × 700 and 100% scaling using the same generated Codex and Claude Code logs. I also checked Rust in Light at 430 × 580. The window uses the system backdrop where Windows supports it. The in-window controls pin, maximize, minimize, and close the widget. I verified a title-area drag, a corner resize, and closing to the tray and reopening.

Home puts the quota meters below the usage summary and the activity calendar above the trend. The compact calendar opens Dashboard Activity. Dashboard opens on Overview with Today totals, token categories, and the local device, project, and session links. Trends and Activity are available there. Projects opens from the main view selector, and Settings returns to the view that opened it. [Current Projects and Activity](WINDOWS_MATCHED_PARITY.md#projects-and-activity-navigation)

![Rust Home with generated usage, Codex limits, and activity.](assets/windows-final-home.jpg)

[Same fixture in Javis](assets/windows-final-reference-home.jpg) · [Compact Light Home](assets/windows-final-compact.jpg) · [Dashboard Overview](assets/windows-final-dashboard.jpg) · [Trends](assets/windows-final-trends.jpg) · [Projects](assets/windows-final-projects.jpg) · [Activity](assets/windows-final-activity.jpg) · [Earlier Settings](assets/windows-final-settings.jpg) · [Codex Limits](assets/windows-final-limits.jpg)

[Current matched Settings captures](WINDOWS_MATCHED_PARITY.md#windows-settings-sections) · [Current Codex Limits states](WINDOWS_MATCHED_PARITY.md#windows-codex-limits-states)

## Session replies

The generated Claude Code session has two prompt groups with one reply each, at 130 and 160 tokens. The Codex archive has two at 160 and 80 tokens. I checked newest-first ordering, expanded the groups, and compared their totals with Javis and the original turn replay. Prompt previews stay in the desktop detail view.

![Rust groups replies under the two generated Claude Code prompts.](assets/windows-final-replies.jpg)

[Second reply](assets/windows-final-second-reply.jpg) · [Archived Codex replies](assets/windows-final-codex-replies.jpg) · [Same Claude Code session in Javis](assets/windows-final-reference-replies.jpg)

The reply cost uses the saved rates for the recorded token categories. The first Claude Code reply in this fixture has 75 input, 35 output, 12 cache-read, and 8 short-cache-write tokens. At $4, $16, $1, and $5 per million, that is $0.000912. Some session estimates can only be shown at session level. Javis displayed $0.0007 for the same first reply. The local Overview also differs from Javis’s interactive flow diagram, and Home uses the local Codex quota reading. [Parity checklist](PARITY_CHECKLIST.md#windows-visual-parity-open)

[Grouped reply replay, fixture identifiers, and screenshot hashes](../benchmarks/windows_final_visual_checks.json)

## Large Windows replay

I ran the 3,160-session fixture on Windows build 26300 with the same Tokscale binary in both apps. Each app completed eight fresh starts, eight existing-profile starts, and two sets of eight live turns. All 16 Today totals matched. I restarted the Javis run after a midnight rollover and used the complete run from the new local day. Rust also checked Yesterday, This Month, and Last 30 Days.

| Measure per app | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today, median of 8 | 5.57 s | 3.36 s |
| Existing profile to Today, median of 8 | 2.02 s | 0.21 s |
| New turn to Today, median of 16 | 2.76 s | 1.96 s |
| Fresh profile to history, median of 8 | — | 11.22 s |
| Existing profile to history, median of 8 | — | 0.21 s |
| Private memory, open, median of 2 runs | 812 MiB | 138 MiB |
| Private memory, hidden, median of 2 runs | 701 MiB | 141 MiB |
| Open CPU, both 20-second samples | 0.611 / 0.611 CPU-s/min | 0.000 / 0.000 CPU-s/min |
| Hidden CPU, both 20-second samples | 0.706 / 0.752 CPU-s/min | 4.848 / 4.836 CPU-s/min |

Today readiness uses visible text in Javis and the matching render event in Rust. The open-window samples use Javis Dashboard and Rust Home. Private memory includes the app and its child processes. The CPU rows show both 20-second samples. [Javis run data](../benchmarks/windows_final_visual_electron_results.json) · [Rust run data](../benchmarks/windows_final_visual_rust_results.json) · [Replay setup](WINDOWS_PORTABLE_BENCHMARK.md#repeat-the-replay)
