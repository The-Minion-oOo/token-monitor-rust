# Windows Sessions visual pass

[Matched Sessions rows and focus](WINDOWS_MATCHED_PARITY.md#windows-sessions-row-layout-and-focus) · [Matched Sessions search and sort](WINDOWS_MATCHED_PARITY.md#windows-sessions-search-and-sort-controls) · [Earlier matched Sessions list](WINDOWS_MATCHED_PARITY.md#sessions-list-and-search) · [Prompt groups](WINDOWS_MATCHED_PARITY.md#session-prompt-groups) · [Session detail date ranges](WINDOWS_MATCHED_PARITY.md#session-detail-date-ranges) · [Earlier Windows screenshots and replay](WINDOWS_FINAL_VISUAL.md)

I opened Javis v0.108.0 and Rust with the same Codex archive and live Claude Code fixture. I compared both Windows views at 900 × 700 content size and 100% scaling. I also checked compact Rust at 430 × 580 in light mode with the largest text setting.

The Sessions list follows the reference layout. Date choices and the period total sit above search and sort. Each row shows the title, model, activity date, token count, and its share of the largest result as a colored bar. Tool filters sit at the bottom. The cost estimates come from the existing session scan. The app keeps one in-memory search index and draws the visible rows.

Opening a row shows a single-session view with a back breadcrumb and expandable replies. I typed **wa**, opened **Warehouse count audit** with Enter, expanded the replies, and went back. Focus returned to the same filtered result. Windows exposed the title, tool, token count, and date in the accessible name for that row. The archived session showed **240 tokens** over two replies. In compact light mode, **Day** showed only the **290-token** Claude Code session.

![Earlier Windows Sessions with the shared Codex and Claude Code fixture.](assets/windows-sessions.jpg)

[Expanded replies](assets/windows-session-details.jpg) · [Compact light mode](assets/windows-sessions-light.jpg) · [Keyboard focus](assets/windows-sessions-keyboard.jpg)

In this earlier build, Rust showed recorded replies in one session-start group. The current comparison covers the prompt groups, recorded reply categories, and per-reply cost. [Current prompt groups](WINDOWS_MATCHED_PARITY.md#session-prompt-groups) · [Parity checklist](PARITY_CHECKLIST.md#windows-visual-parity-open)

## Session search and replies

Both apps found 1,580 sessions for each matching query and zero for the unmatched query on the 3,160-session fixture. Each app ran three independent profiles. Loaded-query timings include 18 matching and 18 unmatched queries per app.

| Session search per app | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Open and show filtered results, median of 3 | 1.61 s | 0.59 s |
| Matching query after open, median of 18 | 64.0 ms | 13.2 ms |
| No-match query after open, median of 18 | 5.3 ms | 13.0 ms |

Both apps showed 240 Codex tokens, 290 initial Claude Code tokens, and 355 Claude Code tokens after the live append. Rust preserved the 240-token total when the same cumulative Codex record appeared twice. [Raw search and turn results](../benchmarks/windows_sessions_visual_results.json)

## Large Windows replay

With Sessions closed, I repeated the 3,160-session replay on Windows build 26300 with the same Tokscale executable. Each app completed eight fresh starts, eight existing-profile starts, and two sets of eight live turns. All 16 Today totals matched. The Rust run also checked Yesterday, This Month, and Last 30 Days.

| Measure per app | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today, median of 8 | 4.95 s | 3.38 s |
| Existing profile to Today, median of 8 | 2.03 s | 0.26 s |
| New turn to Today, median of 16 | 2.66 s | 1.97 s |
| Fresh profile to history, median of 8 | — | 10.31 s |
| Existing profile to history, median of 8 | — | 0.25 s |
| Private memory, open, median of 2 runs | 768 MiB | 132 MiB |
| Private memory, hidden, median of 2 runs | 643 MiB | 133 MiB |
| Open CPU, both 20-second samples | 0.751 / 0.612 CPU-s/min | 0.000 / 0.000 CPU-s/min |
| Hidden CPU, both 20-second samples | 1.084 / 0.518 CPU-s/min | 6.577 / 4.800 CPU-s/min |

Today readiness uses visible text in Javis and the matching render event in Rust. The live and open-window measurements use Javis Dashboard and Rust Home. Private memory includes the app and its child processes. The CPU rows show both 20-second samples in CPU-seconds per minute. [Javis run data](../benchmarks/windows_sessions_visual_electron_results.json) · [Rust run data](../benchmarks/windows_sessions_visual_rust_results.json) · [Replay setup](WINDOWS_PORTABLE_BENCHMARK.md#repeat-the-replay)
