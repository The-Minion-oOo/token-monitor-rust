# Windows visual parity

I reopened the visual checklist after comparing the same Windows views with the same generated usage. Home’s header and navigation are the first changes. There are still visible differences in the rows, charts, and other views. [Checklist](PARITY_CHECKLIST.md#windows-visual-parity-open)

## Comparison setup

I used the installed Javis v0.109.0 and the Rust build from before this change (`2b8405c`). The windows used isolated profiles with the same two generated sessions, Dark mode, 900 × 700 at 100% scaling, and the same date range for each pair. Both apps read the generated Claude Code and Codex transcript events. The workspace paths point to each profile’s own copy. Neither profile had a signed-in Codex account. [Javis v0.109.0](https://github.com/Javis603/token-monitor/releases/tag/v0.109.0)

The fixture has 290 Claude Code tokens on December 13 and 240 Codex tokens on December 1. Day selects December 13, 2026. The 30-day filter selects November 14 through December 13. The two active dates also appear in Home’s activity view. [Session fixture](../benchmarks/windows_session_details.py) · [Capture and build checksums](../benchmarks/windows_matched_parity_checks.json)

## What still differs

| View and state | Javis v0.109.0 | Rust before this change | Work remaining |
| --- | --- | --- | --- |
| Home, Day | [Window capture](assets/windows-matched/home-javis.jpg) | [Window capture](assets/windows-matched/home-rust-before.jpg) | Quota placeholders, model share, recent sessions, activity grid, and line trend. |
| View switcher, Day | [Window capture](assets/windows-matched/selector-javis.jpg) | [Window capture](assets/windows-matched/selector-rust.jpg) | Javis has separate Tools, Models, Devices, and Subscriptions views. The Rust app has tool and model summaries and a local device in Overview. |
| Dashboard Overview, Day | [Window capture](assets/windows-matched/overview-javis.jpg) | [Window capture](assets/windows-matched/overview-rust.jpg) | Both show 290 tokens and the same token categories. Javis opens a separate Dashboard with message count, cache hit rate, live velocity and a connected device, project and session view. |
| Trends by tool, 30 days, token bars | [Window capture](assets/windows-matched/trends-javis.jpg) | [Window capture](assets/windows-matched/trends-rust.jpg) | Both show 240 Codex and 290 Claude Code tokens. In the Dashboard window, the chart modes, cost and filter controls, legend, and daily columns now follow Javis. [Current captures](#windows-dashboard-trends-daily-breakdown) |
| Trends by model, 30 days, token bars | [Window capture](assets/windows-matched/model-trends-javis.jpg) | [Window capture](assets/windows-matched/model-trends-rust.jpg) | In the Dashboard window, the series colors, selection controls, and daily breakdown now follow Javis. |
| Projects, Day | [Window capture](assets/windows-matched/projects-javis.jpg) | [Window capture](assets/windows-matched/projects-rust.jpg) | Both show one project and 290 tokens. The project row now follows Javis. [Current captures](#windows-devices-trends-and-status-views) |
| Activity, retained history | [Home activity](assets/windows-matched/home-javis.jpg) | [Activity tab](assets/windows-matched/activity-rust.jpg) | Both show two active dates. The Javis view is part of Home. Rust also has a dedicated calendar and streaks tab. |
| Sessions, Day, search closed | [Window capture](assets/windows-matched/sessions-javis.jpg) | [Window capture](assets/windows-matched/sessions-rust.jpg) | Both show the same 290-token session. The search, sort, tool filter, and rows now follow Javis. [Current captures](#windows-sessions-details) |
| Session detail, Day, same reply expanded | [Window capture](assets/windows-matched/replies-javis.jpg) | [Window capture](assets/windows-matched/replies-rust.jpg) | Both show 130 tokens for the expanded reply, including 20 cache tokens. Rust displays the cache split as 12 read and 8 write. The layout and per-reply estimates differ. |
| Settings, opened on Day | [Window capture](assets/windows-matched/settings-javis.jpg) | [Window capture](assets/windows-matched/settings-rust.jpg) | The section frame, icons, cards, and switches now follow Javis, except in Multi-device Sync and Plugins. Collection has the Javis tool list, and AI Tool Limits has the provider list. [Current captures](#windows-settings-look) |
| Dashboard Subscriptions | [Window capture](assets/windows-matched/dashboard-subscriptions-javis.jpg) | [Window capture](assets/windows-matched/dashboard-subscriptions-rust.jpg) | Both show the same spend, history, calendar, renewals, and services. [Differences](#windows-dashboard-subscriptions) |
| Appearance, effective Dark, standard text | [Window capture](assets/windows-matched/appearance-javis.jpg) | [Window capture](assets/windows-matched/appearance-rust.jpg) | Javis followed Windows’ Dark setting and Rust explicitly selected Dark. Theme choices, glass controls, and the rest of the section differ. |
| Codex Limits, Day, signed out | [Window capture](assets/windows-matched/limits-javis.jpg) | [Window capture](assets/windows-matched/limits-rust.jpg) | Both show 290 tokens and Unavailable. One **Limits** view now shows every provider, as in Javis. [Current captures](#windows-limits-view) |
| Dashboard session drawer, Day | [Window capture](assets/windows-matched/dashboard-drawer-javis.jpg) | [Window capture](assets/windows-matched/dashboard-drawer-rust.jpg) | Both show the same tokens, cost, context, and token shares. [Differences](#windows-dashboard-drawer) |
| Dashboard Overview with Live Flow, Day | [Window capture](assets/windows-matched/dashboard-live-flow-javis.jpg) | [Window capture](assets/windows-matched/dashboard-live-flow-rust.jpg) | Both show the same totals, workspaces, sessions, and history figures. [Differences](#windows-dashboard-overview) |
| Dashboard Overview with 3D activity, Day | [Window capture](assets/windows-matched/dashboard-activity-3d-javis.jpg) | [Window capture](assets/windows-matched/dashboard-activity-3d-rust.jpg) | Both show the same year from the same camera. [Differences](#windows-dashboard-overview) |

This comparison covers the shared main Windows views. The other Settings panels, signed-in quota states, tray and overlays, mixed DPI, and the remaining themes and sizes are in the checklist for the next passes. Views that only one app has are listed with their entry points above.

## Home header and navigation

This first pass moved Day, Month, and Total next to the title mark and the view switcher and Settings to the footer. The header, date tabs, and footer have changed since. [Current main window](#windows-main-window-header-and-footer)

[Javis reference](assets/windows-matched/home-javis.jpg) · [Rust before](assets/windows-matched/home-rust-before.jpg) · [Rust at 340 × 390 in Light](assets/windows-matched/home-rust-compact.jpg)

![Updated Rust Home in Dark mode at 900 × 700](assets/windows-matched/home-rust-after.jpg)

I checked Day, Month, Total and the additional date menu in Windows. Day showed 290, Month and Total showed 530, and Yesterday showed zero. At 340 × 390, Last 30 Days showed 530 and keyboard activation of Month worked. I opened Settings from Home, closed it, and returned to the same Day total. [Issue #70](https://github.com/The-Minion-oOo/token-monitor-rust/issues/70)

## Home limits panel

I compared Javis v0.109.0 and Rust in Light mode at 100% scaling. Both opened Home on Day with 290 generated tokens. The same generated quota windows came through a local Codex command fixture in Javis and a local transcript fixture in Rust. Both showed **65%** for Session and **80%** for Weekly, with the reset countdown beside each meter.

| Javis v0.109.0 at 900 × 700 | Rust at 900 × 700 |
| --- | --- |
| ![Javis Home with two quota rows](assets/windows-home-limits/reference-populated.jpg) | ![Rust Home with two quota rows](assets/windows-home-limits/after-populated.jpg) |

Both rows fit at 340 × 390. Selecting the panel opened Codex Limits. When Session had already reset, Javis showed **Reset now** and Rust showed only the current Weekly row. Rust also showed both placeholders when the local reading was 16 minutes old. [Compact Rust window](assets/windows-home-limits/after-compact.jpg) · [Empty Rust panel](assets/windows-home-limits/after-empty.jpg) · [Issue #218](https://github.com/The-Minion-oOo/token-monitor-rust/issues/218)

## Home model and session rows

I used the same 430 generated Today tokens in both builds, at 900 × 700 in Light mode and 100% scaling. Claude accounted for 290 tokens (67%) and Codex for 140 (33%). Both Home views showed one running Claude Code session, one Codex session waiting for input, and the same older Codex session under **Recent**.

| Javis v0.109.0 | Rust |
| --- | --- |
| ![Javis Home showing model shares and sessions](assets/windows-home-rows/reference-home-rows.jpg) | ![Rust Home showing model shares and sessions](assets/windows-home-rows/rust-home-rows.jpg) |

At 340 × 390 both apps showed the saved **Fixture mini** alias with 140 tokens and 33%. In Rust, selecting Models opened usage and costs, and selecting **Reconcile dispatch counts** opened that session with the same 140 tokens. Home uses the existing Today and month scans. Local Codex and Claude Code activity comes from transcript events and expires after ten minutes. When a session has more than one model and the latest is unknown, Rust shows the model count. [Compact Rust window](assets/windows-home-rows/rust-compact-alias.jpg) · [Issue #221](https://github.com/The-Minion-oOo/token-monitor-rust/issues/221)

## Home activity and trend

I compared the same generated Codex and Claude Code logs in Light mode on Windows at 100% scaling. Both Home views showed 2,100 Today tokens and 170 active days. The calendar ran from Sunday December 28, 2025 to Monday December 14, 2026. The line showed the latest 45 days with usage, including Today. Its labels were 9/14, 10/28, and 12/14, and both views showed a peak of 5.1K tokens. I set Javis to Tokens for the heatmap.

| Javis v0.109.0 | Rust |
| --- | --- |
| ![Javis Home activity and daily trend](assets/windows-home-activity/javis-home-activity-wide.jpg) | ![Rust Home activity and daily trend](assets/windows-home-activity/rust-home-activity-wide.jpg) |

At 340 × 690, the most recent months were in view on open. In Rust I moved back to older months with horizontal scrolling and used Home and End to move to the first and last calendar weeks. With the trend focused I checked the first date, the next recorded date, and Today. Clicking a tile opened that date in Dashboard Activity. The separate Dashboard calendar retained all 181 active days, a current streak of 3 and a longest streak of 8 after I removed 293 generated log files and restarted.

These captures use token intensity, with the same chart inputs in both apps. Javis also offers cost intensity. The captures show the differences in typography and spacing at the time of the comparison. [Compact Javis window](assets/windows-home-activity/javis-home-activity-compact.jpg) · [Compact Rust window](assets/windows-home-activity/rust-home-activity-compact.jpg) · [Issue #223](https://github.com/The-Minion-oOo/token-monitor-rust/issues/223)

[Current heatmap colors](#windows-home-heatmap-color) · [Change the active-day range in Main](#windows-home-active-days)

### Home trend labels

Settings → Main remembers whether the selected Home trend point uses compact or exact tokens. With 1,234,567 generated tokens, Javis v0.109.0 and Rust showed 1.2M in compact mode and 1,234,567 in exact mode. The Rust tests also checked the same exact count as 1.234.567 in Spanish.

The trend point announces the full count in either mode. Native pointer and keyboard checks at matching sizes remain open.

## Dashboard Overview

I checked the same generated Codex and Claude Code logs on Windows at 900 × 700, 100% scaling, and in Light mode. Both apps showed 290 tokens for Day and 530 for Month. Day had 130 input, 92 cache read, 8 cache write, and 60 output tokens, with a 40% cache hit rate.

| Javis v0.109.0 | Rust |
| --- | --- |
| ![Javis Dashboard Overview with matching Day usage](assets/windows-dashboard-overview/javis-dashboard-overview-wide.jpg) | ![Rust Dashboard Overview with matching Day usage](assets/windows-dashboard-overview/rust-dashboard-overview-wide.jpg) |

I also used two generated workspaces whose Codex and Claude Code sessions shared an ID. Both apps opened **Reconcile dispatch counts** from the Codex workspace and showed 140 tokens, with 100 input and 40 output. Rust opens the actual session view. Javis opens a drawer over its own Dashboard window. [Month in Rust](assets/windows-dashboard-overview/rust-dashboard-overview-month.jpg) · [Rust workspace drill-down](assets/windows-dashboard-overview/rust-dashboard-overview-drill.jpg) · [Javis workspace drill-down](assets/windows-dashboard-overview/javis-dashboard-overview-drill.jpg)

Rust Overview measures the live rate while it is open, including when the footer rate is off. The timed fixture showed 20 tok/s and 4,200 TPM for Codex and 15 tok/s and 3,150 TPM for Claude Code. Each returned to idle after eight seconds. The two units describe output speed and total token consumption, respectively.

At 1110 × 740, both apps put velocity and limits beside the main cards. In Rust, selecting Limits opened the Codex Limits view. [Wide Javis window](assets/windows-dashboard-overview/javis-dashboard-overview-large.jpg) · [Wide Rust window](assets/windows-dashboard-overview/rust-dashboard-overview-large.jpg)

The earlier Rust capture shows unavailable values for Messages and Active time. The separate Dashboard window, summary panels, and Live Flow came later. [Current activity by date range](#dashboard-activity-by-date-range) [Issue #225](https://github.com/The-Minion-oOo/token-monitor-rust/issues/225)

### Day and Month activity

The isolated Javis v0.109.0 Dashboard showed 490 tokens, 3 messages, and 8 minutes for Day. Month added an earlier 210-token reply and showed 700 tokens, 4 messages, and 8 minutes. The Rust tests use the same daily totals and check the rendered values in Light and Dark at 340 and 900 logical points.

Rust uses the local scanner counters when each day matches the selected usage. Both pinned scanners omitted the earlier day’s duration. Rust counts that omission as zero reported time when the daily durations add up to the graph total. Missing message counters and positive days that only exist in retained totals show a dash. Shared-device totals, other date ranges, and matched window captures remain open. [Activity counter tests](../src/windows/dashboard.rs)

### Tool and model flow

The generated 530-token fixture assigns 240 tokens to Codex and 290 to Claude Code. The Javis v0.109.0 graph connected each tool to its model. The Rust check returned the same model totals for Yesterday, then exercised a Week with additional rows and a gap in the model data.

Rust shows the tool and model totals in rows. It keeps a tool’s daily total when model details are unavailable and leaves those tokens unassigned. The separate window, Live Flow, and device scopes came later. [Tool and model reconciliation](../src/windows/dashboard.rs)

## Dashboard Trends token charts

I used the same generated Codex and Claude Code logs on Windows at 900 × 700, 100% scaling, and in Light mode. The model replay matched all daily entries. Both apps showed 51,520 tokens over 30 days and 11,970 over seven days. The 30-day chart covered November 15 through December 14, 2026 and showed 25 days with recorded usage.

| Javis v0.109.0 | Rust |
| --- | --- |
| ![Javis Dashboard Trends and daily model breakdown](assets/windows-dashboard-trends/javis-dashboard-trends-models.jpg) | ![Rust Dashboard Trends and daily model breakdown](assets/windows-dashboard-trends/rust-dashboard-trends-models.jpg) |

With GPT-5.4 selected, both K-line windows showed 280 tokens on December 14 and 0 for that model on December 13. In Rust I switched to the Codex tool filter, returned to the saved model selection, and cleared it. The tool selection stayed in place. [Javis K-line](assets/windows-dashboard-trends/javis-dashboard-trends-kline.jpg) · [Rust K-line](assets/windows-dashboard-trends/rust-dashboard-trends-kline.jpg)

On a separate year-long fixture, both views had 43 recorded days in the 90-day range and 176 recorded days in the 365-day range. Rust flags calendar days whose totals are unavailable. [Earlier Rust 365-day window by tool](assets/windows-dashboard-trends/rust-dashboard-trends-year.jpg) · [Extended history by model](#dashboard-trends-extended-history) · [Issue #227](https://github.com/The-Minion-oOo/token-monitor-rust/issues/227)

## Dashboard Trends daily cost

I used the same generated Codex and Claude Code logs and custom rates in both apps. Both windows ran in Light at 900 × 700 and 100% scaling. The current day had 400 tokens and $0.00300 in estimated cost. The prior day had 260 tokens and $0.00176. Javis rounds the prior day to $0.0018 in its daily breakdown.

| Javis v0.109.0 | Rust |
| --- | --- |
| ![Javis Trends daily cost by model](assets/windows-dashboard-trend-costs/javis-dashboard-cost-models.jpg) | ![Rust Trends daily cost by model](assets/windows-dashboard-trend-costs/rust-dashboard-cost-models.jpg) |

The Rust Codex model filter showed 140 tokens and $0.00124 for the current day. I removed the generated Claude Code log for the prior day and refreshed. The ledger kept its 260 tokens, and the cost disappeared from the chart and ledger. The current day's cost stayed at $0.00300. [Rust cost K-line](assets/windows-dashboard-trend-costs/rust-dashboard-cost-kline.jpg) · [Retained day with unavailable cost](assets/windows-dashboard-trend-costs/rust-dashboard-cost-retained.jpg) · [Issue #230](https://github.com/The-Minion-oOo/token-monitor-rust/issues/230)

## Dashboard Trends extended history

I compared the same generated activity and model prices on both apps at 900 × 700 in Light at 100% scaling. Every recorded daily model count matched.

| Range | Recorded days | Tokens in both apps |
| --- | ---: | ---: |
| 90 days | 43 | 94,150 |
| 365 days | 176 | 383,460 |
| All | 181 | 396,900 |

| Javis v0.109.0 | Rust |
| --- | --- |
| ![Javis All daily model history](assets/windows-dashboard-trends-all/javis-trends-all-models.jpg) | ![Rust All daily model history](assets/windows-dashboard-trends-all/rust-trends-all-models.jpg) |

All covered December 10, 2025 through December 14, 2026. The older generated day stayed outside the 370-day window. The Javis history reported $3.20124 in this window with the generated rates. Both cost charts show 62.8% Claude Code and 37.2% Codex. Rust rounds those visible model costs to $2.01 and $1.19. [Rust All cost](assets/windows-dashboard-trends-all/rust-trends-all-cost.jpg) · [Javis All cost](assets/windows-dashboard-trends-all/javis-trends-all-cost.jpg)

I checked one selected model in the 365-day range and returned to both models. After removing the generated logs, Rust still showed 181 recorded days and 396.9K tokens. It marked the model names and costs as unavailable. [Selected model](assets/windows-dashboard-trends-all/rust-trends-365-model-filter.jpg) · [Retained token history](assets/windows-dashboard-trends-all/rust-trends-all-retained.jpg) · [Issue #234](https://github.com/The-Minion-oOo/token-monitor-rust/issues/234)

## Projects and Activity navigation

I used the same generated workspaces in both apps at 900 × 700 and 340 × 550 in Light at 100% scaling. Both Day views showed 350 tokens across two projects, 210 in `demo-client` and 140 in `demo`. Both Month views showed 560 tokens with 420 in the Claude Code workspace.

| Javis v0.109.0 | Rust |
| --- | --- |
| ![Javis Projects showing two generated workspaces](assets/windows-projects-activity/javis-projects-wide.jpg) | ![Rust Projects showing the same generated workspaces](assets/windows-projects-activity/rust-projects-wide.jpg) |

The Rust search reduced two groups to one and kept the 350-token Day total. An unmatched search showed **No matching projects**. After I removed both generated Day logs, the empty range showed **No project usage in this date range**. Opening Settings from Projects and closing it preserved the search. The selection regression covers two workspaces with the same name and a Dashboard visit between project reports. [Compact Projects](assets/windows-projects-activity/rust-projects-compact.jpg) · [Filtered list](assets/windows-projects-activity/rust-projects-filtered.jpg) · [Empty Day](assets/windows-projects-activity/rust-projects-empty.jpg)

I selected the previous day on Rust Home. The Activity calendar opened on December 13 with 210 Claude Code tokens. Javis also shows daily activity through its dashboard. [Selected Activity day](assets/windows-projects-activity/rust-activity-from-home.jpg) · [Issue #232](https://github.com/The-Minion-oOo/token-monitor-rust/issues/232)

### Local project cost

Projects shows an estimated cost beside each token total. A partial estimate marks the subtotal when some tokens have no price. Details group matching model aliases under the same tool. In that version, workspaces with the same name kept their own usage and cost.

```mermaid
flowchart LR
    Report["Tokscale workspace rows"] --> Projects["Projects grouped by workspace"]
    Projects --> Cost["Tokens and estimated cost"]
    Projects --> Models["Model aliases within each tool"]
```

I replayed the same generated workspaces and custom prices with Javis v0.109.0 and Rust. Both Day views reported 11,200 Codex tokens at $0.1056 and 16,800 Claude Code tokens at $0.1248. Rust also checked the estimates after switching to 7D, Month, and 30D. The grouped-row regression covers two workspaces with the same name, a partial estimate, and an unassigned row with unavailable pricing.

Local project estimates use workspace data from the source logs. Cross-device project grouping came later. The updated Light and Dark captures remain open. [Project replay](../benchmarks/windows_dashboard_projects.py)

### Cross-device project groups

Two generated device reports spelled Café with different case and Unicode forms. The Javis renderer and the Rust receiver grouped them under **Café** with 100 tokens, $0.40 in estimated cost, and 40 unpriced tokens. The Rust receiver returned the same rows from the Rust and Javis Hubs. The local Windows project stayed private in the same replay. [Hub replay](WINDOWS_HUB_PROJECTS.md)

## Large Windows replay

I ran both builds on Windows 11 build 26300 on a Ryzen 7 9800X3D. Both used fresh copies of the same 3,160-session workload and the Tokscale executable bundled with Javis v0.109.0. I passed that scanner to the Rust build so both runs used the same executable. The Rust executable matches the checksum of the updated Home captures.

| Measure per app | Javis v0.109.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today, median of 8 | 6.39 s | 3.86 s |
| Saved profile to Today, median of 8 | 2.07 s | 0.28 s |
| New turn to updated Today, median of 16 | 2.64 s | 2.01 s |
| Fresh profile to history, median of 8 | — | 11.91 s |
| Saved profile to history, median of 8 | — | 0.27 s |
| Open private memory, median of 2 | 752 MiB | 140 MiB |
| Hidden private memory, median of 2 | 629 MiB | 142 MiB |
| Open CPU, both 20-second samples | 0.470 / 0.283 CPU-s/min | 0.000 / 0.047 CPU-s/min |
| Hidden CPU, both 20-second samples | 1.363 / 1.130 CPU-s/min | 4.993 / 6.476 CPU-s/min |

Each app showed the expected totals on all 16 live updates. Javis readiness uses visible Today text. Rust readiness uses the matching render event. History readiness covers Yesterday, This Month, and Last 30 Days in Rust. The open resource samples compare Javis Dashboard and Rust Home and include child processes. Rust used more CPU in both hidden-window samples. [Javis raw data](../benchmarks/windows_matched_home_electron_results.json) · [Rust raw data](../benchmarks/windows_matched_home_rust_results.json) · [Replay commands](WINDOWS_PORTABLE_BENCHMARK.md#repeat-the-replay)

## Sessions list and search

I compared the local Sessions list in Javis v0.109.0 and Rust with the same two generated sessions, 100% Windows scaling, and Light mode. Both Day views showed one 290-token Claude Code session. Month and Total showed 630 tokens. Most tokens put the older 340-token Codex session first. Newest put the Claude Code session first.

| Javis v0.109.0 at 900 × 700 | Rust at 900 × 700 |
| --- | --- |
| ![Javis Sessions sorted by token count](assets/windows-sessions-list/javis-wide.jpg) | ![Rust Sessions sorted by token count](assets/windows-sessions-list/rust-wide.jpg) |

When both tools were present, the footer listed All, Claude Code, and Codex. Selecting Codex narrowed the list to 340 tokens while the period total stayed at 630. I checked matching and unmatched titles, returned to the same search from Settings, and used Escape to clear the query and then close search. The second Escape returned focus to Search sessions.

Both lists fit at 340 × 390. Rust marks the period cost as partial when a session lacks a price. [Retained sessions after source logs are removed](#retained-sessions-after-source-logs-are-removed) · [Current cache share](#session-cache-share)

[Compact Javis window](assets/windows-sessions-list/javis-compact.jpg) · [Compact Rust window](assets/windows-sessions-list/rust-compact.jpg) · [Rust title search](assets/windows-sessions-list/rust-search.jpg) · [Issue #237](https://github.com/The-Minion-oOo/token-monitor-rust/issues/237)

## Session cache share

I checked the cache labels from Javis v0.109.0 against the Rust Sessions row with generated usage. Both use the recorded input and cache counts.

| Generated input | Cache share |
| --- | --- |
| Two fifths of the input came from cache | 40% |
| A positive share below one percent | <1% |
| Cache writes are present and no input came from cache | 0% |
| No cache reads, writes, or explicit miss report | No share shown |
| All input came from cache | 100% |

The Rust row check covered source and retained sessions and verified that their totals stayed the same. Javis can also show 0% when a provider explicitly reports a cache miss. Rust leaves the share blank when a native total does not include an input denominator. Call counts and live activity came later. A matched window capture remains open. [Rust row checks](../src/windows/sessions.rs)

## Session call counts

With repeated usage rows in the generated Codex and Claude Code sessions, both pinned Tokscale builds returned two recorded calls for each tool. Rust shows those counts beside cache share when all grouped rows provide a count. Date filters keep the whole-session count. The call count stays blank for incomplete reports and older retained rows.

Matched window captures and native keyboard checks remain open.

## Retained Sessions after source logs are removed

I removed the generated Codex transcript after both apps had read it, then restarted both apps with their existing profiles. At 900 × 700 in Light mode and 100% Windows scaling, the retained Codex row still showed 240 tokens. Day showed the current 290-token Claude Code session. Total showed both sessions and 530 tokens.

| Javis v0.109.0 after restart | Rust after restart |
| --- | --- |
| ![Javis Sessions with the generated Codex row marked Archived](assets/windows-sessions-retained/javis-retained.jpg) | ![Rust Sessions with the same 240 tokens marked Retained usage](assets/windows-sessions-retained/rust-retained.jpg) |

Javis kept the saved title **Warehouse count audit** and its model. Rust showed **Retained Codex session** with the recorded day and token count. Opening the row showed which details were unavailable after the transcript was removed. The Rust list showed one row after I restarted it with retention turned off.

The archive test checks the same session ID in two tools, totals measured over different daily ranges, and matching the displayed date in a search. A corrupt archive day flags a partial result. [Retention tests](../src/history.rs) · [Issue #239](https://github.com/The-Minion-oOo/token-monitor-rust/issues/239)

## Session live activity

Local session rows show Running or Waiting when the existing transcript reader has a recent signal for the same tool and session. The test checks that an expired timestamp or a timestamp in the future leaves the row idle. Retained history shows its recorded date.

Javis v0.109.0 also uses process presence for its live session state. Verifying the same live lease, matching window captures, and native keyboard checks remain open.

## Saved Codex titles in retained Sessions

I deleted the same generated Codex transcript and reopened both apps at 900 × 700 in Light mode and 100% Windows scaling. Both kept **Warehouse count audit** with 240 tokens alongside the 290-token Claude Code session. Rust also found the archived row when I searched **codex warehouse**.

| Javis v0.109.0 after restart | Rust after restart |
| --- | --- |
| ![Javis Sessions retaining the saved Codex title and 240 tokens](assets/windows-retained-codex-titles/javis-wide.jpg) | ![Rust Sessions with the saved Codex title and retained usage](assets/windows-retained-codex-titles/rust-wide.jpg) |

The Rust replay found the name in the native SQLite index, picked up a rename from the Codex session index, and displayed a generic retained title after both metadata sources were removed. The lookup runs within one local Codex source. Ambiguous IDs, extra Codex roots and WSL keep the generic label for retained rows.

[Retained title search](assets/windows-retained-codex-titles/rust-search.jpg) · [Issue #241](https://github.com/The-Minion-oOo/token-monitor-rust/issues/241)

## Claude Code process activity

For existing local Claude Code rows, Windows can use Running, Waiting, or Idle from a registry record after it verifies the process ID and creation time. An Idle reading can override recent transcript activity. The transcript state returns when the registry reading expires or the process is gone.

The Rust tests used a controlled Windows process and temporary registry. They checked termination, a mismatched creation time, lease expiry, and a registry behind a junction. The Javis v0.109.0 comparison used generated registry records and supplied process start times to its reader. Native Claude installations remain open. Running sessions of other tools came later, from their own files.

## Session prompt groups

I opened the same generated Claude Code session in both apps on Day, in Dark mode at 100% Windows scaling. Both showed 290 tokens across two prompts. The first prompt kept one 130-token reply and one Read action after I repeated the reply in the transcript. The second kept a 160-token reply. I checked both groups at 900 × 700 and 340 × 550. A pointer click on the Rust group switched the expanded reply while Windows accessibility was active.

| Javis v0.109.0 at 900 × 700 | Rust at 900 × 700 |
| --- | --- |
| ![Javis with the first prompt expanded](assets/windows-session-prompt-groups/javis-wide.jpg) | ![Rust with the first prompt expanded](assets/windows-session-prompt-groups/rust-wide.jpg) |

| Prompt | Input | Output | Cache read | Cache write | Tokens | Javis estimate | Rust estimate |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Count the items on the first shelf | 75 | 35 | 12 | 8 | 130 | $0.000723 | $0.000912 |
| Check the next shelf | 55 | 25 | 80 | 0 | 160 | $0.000889 | $0.000700 |

The fixture uses USD per million tokens of $4 input, $16 output, $1 cache read, and $5 short cache write. Both session estimates total $0.001612. Javis splits that cost by each prompt’s share of the session’s tokens. Rust uses the recorded reply categories and rates. Chrome and row spacing differ in this comparison. [Current date ranges and expanded prompts](#session-detail-date-ranges)

[Compact Javis window](assets/windows-session-prompt-groups/javis-compact.jpg) · [Compact Rust window](assets/windows-session-prompt-groups/rust-compact.jpg)

## Windows Settings sections

I opened collapsed Settings on the same generated 290-token Day in Javis v0.109.0 and Rust. Both windows were in Dark mode at 100% scaling. General, Main, Window, and Appearance were visible at 340 × 390. The 900 × 700 windows showed the same nine shared sections in order. Rust keeps Status, Discord, and Import below the shared sections.

| Javis v0.109.0 at 900 × 700 | Rust at 900 × 700 |
| --- | --- |
| ![Javis with the shared Settings sections collapsed](assets/windows-settings-sections/javis-wide.jpg) | ![Rust with the shared Settings sections collapsed](assets/windows-settings-sections/rust-wide.jpg) |

I opened Collection, scrolled to Sync, and opened it directly. Collection closed, Sync stayed in view, and the usage footer stayed visible. In the compact Rust window, Shift+Tab moved focus to Import. Space opened it and Enter closed it without moving focus off the heading. Closing Settings returned to Home with the same usage.

Language is under General on Windows. The compact replay checks the same seven choices and date formats, a saved language after restart, and switching back to English. Section icons, summaries, and expanded control layouts still differ.

[Compact Javis window](assets/windows-settings-sections/javis-compact.jpg) · [Compact Rust window](assets/windows-settings-sections/rust-compact.jpg) · [Language replay](../benchmarks/desktop_locale_replay.py)

### Saved Windows zoom

Open **Settings → Appearance** to set zoom from 70% to 160%. Text size stays separate. The reset button beside **Zoom** returns it to 100%. **Ctrl + +**, **Ctrl + -**, and **Ctrl + 0** change the saved zoom from the main window. Imported profiles keep the zoom they recorded.

I replayed the Windows Appearance settings with generated Codex and Claude Code usage. Javis v0.109.0 and Rust both reopened at 125% zoom with Largest text and 400 Today tokens. The Javis renderer reported a device scale of 1.25 at 100% Windows scaling. The Rust layout test checked the date controls at the logical width of a 340-pixel window with Largest text and 160% zoom. The zoom shortcuts leave the recorded key combination available while the shortcut recorder is open. Native drag, mixed-DPI interaction, and updated captures remain open. [Appearance replay](../benchmarks/windows_appearance.py) · [Profile import replay](../benchmarks/desktop_import_replay.py)

### Dashboard text size

The Dashboard follows the text size too. I set it to Largest in both apps and captured the Overview at 1180 × 900 with the same generated usage. Javis ran v0.114.0. The large totals keep their size in both. Rust shows a monitor for every device. Javis can also show a laptop, a mini PC or a server, which it finds out from Windows or takes from the settings.

![Rust and Javis v0.114.0 side by side: the Dashboard with the largest text size.](assets/windows-matched/dashboard-text-size.jpg)

### Window level

The Windows caption pin, the tray menu, and Settings → Window share the saved Floating, Normal, and Desktop Pinned selection. The tests reopened all three modes, checked an unreadable preference, and verified that a failed save keeps the existing selection.

Javis v0.109.0 starts in Floating. Rust keeps Normal as the default for existing profiles. Matched window captures and native window ordering remain open.

## Windows Codex Limits states

I opened Limits on the same generated 290-token Day in Javis v0.109.0 and Rust. Both windows were in Dark mode at 100% Windows scaling. At 900 × 700, both showed 65% remaining for Session, 80% for Weekly, and 84 credits from the same generated App Server reading. Both used the same reset timestamps. The countdowns round at different precisions.

| Javis v0.109.0 with a current reading | Rust with a current reading |
| --- | --- |
| ![Javis with the generated session and weekly quota meters](assets/windows-codex-limits-states/javis-current-wide.jpg) | ![Rust with the matching meters and credit balance](assets/windows-codex-limits-states/rust-current-wide.jpg) |

The Rust reading expired after five minutes, showed the exact check time, and hid the percentages and credit balance. I marked the same generated values stale in the isolated Javis run. Javis kept the values visible with a stale label. I then made the Rust refresh fail and checked that the old values stayed hidden.

At 340 × 390, both apps showed a signed-out state with no quota meters when the generated account response had no account and required sign-in. Rust kept generic read failures separate from a confirmed sign-out. Closing Settings returned to Limits with the same Day total. [Codex App Server account response](https://learn.chatgpt.com/docs/app-server#1-check-auth-state)

[Javis stale reading](assets/windows-codex-limits-states/javis-stale-wide.jpg) · [Rust expired reading](assets/windows-codex-limits-states/rust-stale-wide.jpg) · [Javis signed out](assets/windows-codex-limits-states/javis-signed-out-compact.jpg) · [Rust signed out](assets/windows-codex-limits-states/rust-signed-out-compact.jpg)

### Codex reset counts

Both apps showed 65% remaining and 84 wallet credits from a generated Codex App Server reading. A separate `rateLimitResetCredits.availableCount` of 2 displayed as **2 resets** after Credits. With the same reading and a count of 0, both kept the wallet balance and omitted the reset note. Both apps gave the same result when the count was sent as a nested remaining count. The Rust exchange test also keeps reset counts from other limit buckets out of the Codex card. [Rust replay conditions](../src/windows/codex_limits/rpc.rs)

The comparison used generated replies with no signed-in account. Account controls, reset expiration details, and the updated window capture remain open.

## Session detail date ranges

I opened one generated Claude Code session in both apps at 900 × 700 in Dark mode and 100% Windows scaling. One reply was from the previous month. A second prompt started yesterday and had replies on both sides of midnight. The last prompt and reply were from today.

| Range | Javis v0.109.0 replies | Rust replies |
| --- | ---: | ---: |
| Day | 290 tokens | 290 tokens |
| Yesterday | 60 tokens | 60 tokens |
| Month | 350 tokens | 350 tokens |
| Total | 390 tokens | 390 tokens |

| Javis v0.109.0 on Day | Rust on Day |
| --- | --- |
| ![Javis with the two Day prompts expanded](assets/windows-session-date-detail/javis-wide.jpg) | ![Rust with the same two Day prompts expanded](assets/windows-session-date-detail/rust-wide.jpg) |

Day kept the prompt from yesterday and showed only its 160-token Read reply. Yesterday showed its 60-token Edit reply. Rust kept the same session open while I changed dates. The Settings footer showed the selected date total and returned to the same session. After I appended a nine-token reply, Day rose to 299 and both Rust groups stayed expanded.

The unit test covers missing and partial usage, numbering the visible replies, and keeping expanded groups after a transcript refresh. [Date and expansion regression](../src/windows/sessions/prompt_rows.rs)

### Unpriced replies

The generated mixed prompt showed a known amount of USD 0.25 and 100 measured tokens with no price. Javis v0.109.0 and Rust both kept the known amount alongside the unpriced count. A known zero stayed visible. A reply with unavailable usage kept its price field blank.

The Rust reply label fits within the layout at 340 and 900 egui points in Light and Dark. The matched window captures, row spacing, and provider rate comparisons remain open. [Rust reply layout check](../src/windows/sessions.rs)

## Windows Tools view

Today showed 260 Claude Code tokens with **Daily Claude** and 140 Codex tokens with **Daily Codex**. The estimated costs were $0.00176 and $0.00124, with zero unpriced tokens. Javis v0.109.0 returned the same rows from the generated sessions. The bars compare each tool with the most used one, so Claude Code fills its bar and Codex reaches 54%. [Focused replay](../benchmarks/windows_tools_usage.py)

Each row shows the tool's logo, name, tokens, estimated cost and bar. A press opens it to **Input (Cache Hit)**, **Input (Cache Miss)** and **Output**, and closes the row that was open. **Tokens** and **Models** next to the settings button switch an open tool between those numbers and its models. A row with unpriced tokens adds **+ ?** to its cost. A period without usage shows four empty rows under the reason. I compared the closed and open rows with Javis v0.108.0 at 480 × 900 in Light and Dark, and in Spanish at 340 × 690. [Rust rows test](../src/windows/usage_rows.rs)

Native keyboard checks remain open.

## Expanded Tools model order

The generated Codex rows used 401 tokens and $1.51. Javis v0.109.0 and Rust ordered the models as delta (101 tokens), beta and gamma (100 tokens and $0.70 each), then alpha (100 tokens and $0.10). Equal token counts use the recorded cost. The model ID breaks a remaining tie.

## Windows Models view

The Javis v0.109.0 renderer and the Rust compact layout test placed Daily Claude first by tokens and Daily Codex first by estimated cost. The generated total was split 260 and 140 tokens, with estimated costs of $0.17 and $0.42. The fixture also included 35 unpriced Codex tokens. Searching for `daily co` kept Daily Codex in the Rust list. [Rust layout test](../src/windows/models_view.rs)

Models uses the same rows as Tools, with the logo of the model's vendor. The search is behind the icon beside the cost, and **Clear search** appears when nothing matches. The ranking is only in Settings.

| Javis v0.108.0 | Rust |
| --- | --- |
| ![Javis Models with an open row in Light mode](assets/windows-matched/logos-models-javis.jpg) | ![Rust Models with an open row in Light mode](assets/windows-matched/logos-models-rust.jpg) |

Home, Limits, Sessions, the Dashboard, Subscriptions, Devices, Status, the tool and provider lists, the Edge Dock, the tray icon, the bubble, and the Hub’s sessions use the same logos. Where I found no clear terms for using a logo, as for Factory Droid and Zed, Rust shows the first letter. A model from an unknown company keeps its color. The generated Qwen session has 120 reasoning tokens that Javis leaves out of its total.

The date controls were compared later. Native keyboard checks remain open.

## Saved Models ranking

Windows Models keeps its token or estimated-cost ranking after reopening. With the generated 140-token Codex row at $0.42 and 260-token Claude Code row at $0.17, both Javis v0.109.0 and Rust put Codex first when ranked by cost. A range without prices uses token order and keeps the saved choice for priced ranges. Home keeps token order.

The Rust layout test reopens the profile after saving and checks token order, cost order, and alias search. A separate test checks failure and retry when the ranking preference cannot be written. [Current Main and Models results](#windows-main-model-ranking) include native Rust and Javis captures and a reference renderer replay. The V16 keyboard comparison remains open.

## Compact and wide header checks

The Rust layout test checks Home date controls and Dashboard tabs and date controls in Light and Dark at 340 × 390 and 900 × 700 logical points. Each English label must fit inside the rendered area, and rendering must preserve the selected Month and Overview. [Rust layout test](../src/windows.rs)

The paired Javis window captures, native keyboard navigation, and mixed-DPI checks remain open.

## Dashboard activity by date range

I replayed the same generated Codex and Claude Code logs on Javis v0.109.0 and Rust. The fixture included three messages today and one Claude Code message on each of five earlier dates. Two of those dates were in the previous month. Both apps displayed the same counts and rounded active time.

| Range | Tokens | Messages | Active time |
| --- | ---: | ---: | ---: |
| Today | 490 | 3 | 8m |
| Yesterday | 210 | 1 | 0m |
| Week | 700 | 4 | 8m |
| Last 7 days | 910 | 5 | 8m |
| Last 30 days | 1330 | 7 | 8m |
| Month | 1120 | 6 | 8m |

I opened Overview after Home had collected the initial totals. A new reply in Last 30 days brought the Rust view to 1,470 tokens, 8 messages, and 9m. I removed one prior-month log and refreshed. Rust kept the 1,470 retained tokens and left Messages and Active time blank because the logs no longer accounted for all retained tokens. The calendar test also checks a Sunday at the start of a month and the 30-day cutoff.

The separate Dashboard window came later. Matched native captures remain open.

## All Time Dashboard activity

I compared local All Time activity against Javis v0.109.0 with the same generated Codex and Claude Code logs. The fixture included a session from 400 days earlier. Both apps showed 1,750 tokens, 9 messages, and 8m.

I used the small replay fixture, added a second Codex reply two minutes before the replay, and added one Claude Code reply on each of six earlier days. The offsets were 1, 4, 12, 24, 34, and 400 days. [Fixture generator](../benchmarks/windows_baseline.py)

Rust reused the lifetime scanner graph. A new reply brought the counters to 1,890 tokens, 10 messages, and 9m. After I removed an older log, All Time covered the available logs and showed 1,680 tokens, 9 messages, and 9m. Last 30 days kept 1,470 retained tokens and left the activity counters blank. [Existing All Time coverage](WINDOWS_MODEL_PRICING.md#compare-with-javis)

The separate Dashboard window, summary panels, and Live Flow came later. Matched native captures remain open.

## Recent Tools costs and model rows

I replayed the same generated Codex and Claude Code logs in Javis v0.109.0 and Rust. Both apps showed the same per-tool token counts, estimates, and expanded model rows across the four ranges. The table shows the totals across tools.

| Range | Tokens | Estimated USD |
| --- | ---: | ---: |
| Yesterday | 260 | $0.00176 |
| Week | 660 | $0.00476 |
| Last 7 Days | 660 | $0.00476 |
| Last 30 Days | 920 | $0.00652 |

The fixture uses the existing Windows Tools pricing example plus one further Claude Code reply 12 days earlier with the same token usage as yesterday's reply. The Week result uses the Sunday boundary. [Fixture and pricing setup](../benchmarks/windows_tools_usage.py)

After I removed yesterday's Claude Code log, Rust kept the 920 archived tokens in Last 30 Days and left costs and model rows unavailable. Restoring the file and refreshing brought the same rows and prices back. The scanner's existing recent model scan reads the four additional windows in the same batch. A range needs matching dated source data before Tools shows its details.

The remembered middle date tab came later. Native layout and keyboard checks still need work.

## Shared usage date tabs

I checked Javis v0.109.0 with the generated Tools fixture. Last 30 Days stayed selected while switching between Models, Home, and Tools. On reopening after selecting Day, the middle button still showed 30D.

Rust uses the same date selection across those three views. The running fixture kept 920 tokens and two model rows when moving between Tools and Models. With Day set as the startup range, the reopened profile showed 400 tokens and kept 30D in the middle. Rust applies the saved default range at startup and when opening Home from the tray. [Default range](WINDOWS_HOME.md)

The middle button selects its range on the first click and opens the menu when clicked again. The egui test exercised mouse clicks, Arrow Up and Down, Enter, Escape, Tab, and Shift-Tab. The profile test kept unsaved layout edits separate from the date preference and retried a failed save. Native keyboard checks and matched window captures remain open.

## Custom usage date tabs

Open Settings → Main → Date tabs to choose three to six ranges for Home, Tools, and Models. Click a tab to move it between Shown and Available. Drag the tabs or use Alt+Left and Alt+Right to change the order. Reset date tabs restores the three default buttons and the remembered middle range.

| Check | Javis v0.109.0 | Rust |
| --- | --- | --- |
| Show, hide, and reorder tabs | Up to six distinct ranges. | Up to six distinct ranges. |
| Remove the active range | Selects the first shown range. | Selects the first shown range. |
| Reopen with the initial range hidden | Opens the first shown range. | Opens the first shown range and keeps the configured startup choice for when it becomes visible. |
| Reset while a custom middle range is selected | Restores the remembered middle range. | Restores the remembered middle range. |

The Javis run used an isolated profile. Rust tests exercised pointer and keyboard input in egui, both themes at 212.5, 340, and 900 logical pixels, a failed settings write, and reopening. With Day configured and hidden, the running Rust fixture showed Week with 660 tokens in Tools and Models. With Last 30 Days configured and shown, both views reported 920 tokens. Matched Windows captures and native input checks remain open.

## Session detail ID and controls

Open a local session and select **Copy ID** beside the ID. Codex uses the conversation UUID from the opened transcript when it is available. A filename with several UUIDs needs a transcript to confirm which ID to show. The sort button appears when the selected date range has recorded prompt rows.

| Check | Javis v0.109.0 | Rust |
| --- | --- | --- |
| Codex rollout filename with two UUIDs | Copied the ID from the first transcript metadata record. | Used the same ID in the clipboard command. |
| Claude Code conversation | Copied the session ID. | Used the session ID in the clipboard command. |
| Missing Codex transcript with an ambiguous filename | Hid the ID and sort controls. | Hides Copy ID for ambiguous or path-like keys and shows sorting only when there are prompt rows. |

The running Rust fixture reopened one reply from each tool. Codex reported 100 input and 40 output tokens. Claude Code reported 150 input and 60 output tokens. The egui tests verified copying the full ID and pressing Enter on Back after loading. The controls fit at 212.5, 340, and 900 logical pixels with 120% text in both themes. Matched Windows captures and native clipboard checks remain open.

## Session detail refresh and scroll position

When a local session refreshes, the prompt or expanded reply already in view keeps its position within the list. Matching groups stay expanded as new replies arrive. When the row disappears, the list keeps the previous scroll offset within the new bounds. A refresh at the top stays at the top.

I used a generated Codex transcript with 24 prompts in Javis v0.109.0. After appending a prompt, the same expanded reply stayed at the same offset. I also checked a refresh at the top and a refresh after removing the visible row. In the running Rust fixture, the same generated transcript went from 24 prompts and replies to 25 after refresh.

Rust’s egui scroll-area test moved the viewport by one row when a prompt appeared above it and verified that the next frame held the same position. Separate tests covered repeated prompts, an earlier usage entry receiving its first reply, and a change of sort or date range. Native Windows scrolling and matched captures remain open.

## Compact detail token counts

Open **Settings → Appearance**, and turn on **Compact detail tokens**. This changes token counts in Tools, Models, Projects, and Sessions. Click a count or press Enter or Space on it to switch the visible detail counts together. The app starts in compact mode next time if the setting is still on.

Javis v0.109.0 and Rust used the same K/M/B rounding on nine generated values. I also compared ten values using Simplified and Traditional Chinese, Japanese, Korean, and the K/M/B fallback in Spanish. The checks included 1,150 → 1.1K, 1,250 → 1.3K, and 999,950 → 1M. The Rust session tests checked both source and retained rows. Clicking the count switched the numbers while the title and lower row still opened the session.

In the running Javis session view, three generated counts changed together. Enter preserved focus and left the prompt collapsed. The exact counts carried through closing and reopening the session. Space and a click switched the display, and disabling and re-enabling the preference returned it to compact mode.

Native Windows screen-reader and matched Light and Dark captures remain part of the visual acceptance pass.

## Separate Windows Dashboard Overview

Open the view switcher and choose **Open Dashboard window**. The Overview has its own date range. Open it again to restore that window. Closing it saves its normal bounds and leaves the widget available. The in-widget Dashboard route continues to use the same Overview cards.

I used one generated Codex session and Claude Code sessions from Today and yesterday. Javis v0.109.0 and Rust both showed 350 tokens for Today and 560 for Week. A new Codex reply brought Week to 700 in both apps. The Rust test kept the widget hidden while the separate Dashboard was minimized, restored, and updated. Closing the Dashboard left Today at 490 when the widget was shown again.

The separate Trends and Subscriptions tabs and Dashboard settings came later. Native taskbar input, Narrator, and matching window captures remain open. The window placement test covers the saved normal bounds and a monitor with a negative horizontal coordinate.

## Separate Windows Dashboard Trends

Click the Home activity chart or press Enter or Space on it to open **Trends** in the main window. The arrow keys still move between recorded dates. Choose **Dashboard** at the end of the view menu, then **Trends** in the separate window. Reopening an already open Dashboard keeps its tab, range, chart mode, and filters.

I compared the actual Trends chart and daily breakdown with Javis v0.109.0 on Windows. The generated Codex and Claude Code sessions covered four dates across the 7D, 30D, and 90D ranges. Both apps showed 840, 1,400, and 2,030 tokens respectively. The Codex tool filter showed 980 tokens, and the Claude Sonnet model filter showed 1,050. The 90D K-line used the same generated prices and the ledger totaled $0.01704. After reopening Trends and refreshing, both apps showed 2,170 tokens with the existing selection.

The separate Subscriptions tab came later. Matched native window captures and Narrator remain open.

### Separate Windows Dashboard Subscriptions

Subscriptions is the third tab in the separate Dashboard. Plans and top-ups use the same saved records and editors as the widget. The billing month is independent of the Overview and Trends date ranges.

| Generated readout | Javis v0.109.0 | Rust |
| --- | ---: | ---: |
| Monthly spend | $80 | $80 |
| Annualized | $960 | $960 |
| This month's API value | $288 | $288 |
| This month's value multiple | 3.6× | 3.6× |

Both apps read the same generated usage, prices, and payment dates. The $240 annual plan contributed $20 per month. The $40 monthly plan and this month's $20 top-up brought the total to $80. The prior month's $100 top-up and the observed balance stayed out of the total.

I changed the current top-up to $30 in the widget. The separate Dashboard updated to $90 and kept it after closing the window and restarting the app. The next-month replay showed $60 in active plans and cleared the prior month's API cost.

The billing calendar and the cashflow history came later. Native layout captures are still open.

### Separate Windows Dashboard Live Velocity

The separate Dashboard has a Live Velocity switch under Settings. It starts on. Turning it off gives the Overview headline the full row and moves the running-session count there. The setting stays with the Dashboard when the window or the app closes.

| Generated check | Javis v0.109.0 | Rust |
| --- | --- | --- |
| Live Velocity on with a new Codex reply | Live reading | Live reading |
| Live Velocity off with one running session | 1 active in the headline | 1 active in the headline |
| Next reply with Live Velocity off | 630 tokens | 630 tokens |
| Leave Live Velocity off and restart | Off | Off |

The widget's live rate and the Dashboard switch are independent. Open app settings brings the main Settings page forward. The remaining Dashboard settings and side-by-side native layout captures are still open.

### Separate Windows Dashboard usage bar grouping

Dashboard Settings can group the usage bar by AI tools or Token types. AI tools is the default. The separate Dashboard saves its choice without changing the widget. Focusing the token breakdown exposes exact counts.

With the same generated Codex and Claude Code logs, both apps showed 260 tokens for Today, 140 for Yesterday, and 400 for Week, 7D, 30D, Month, and All Time. Today’s tool slices were 140 Codex and 120 Claude Code. The token slices were 110 input, 80 cache read, 10 cache write, and 60 output.

Both apps kept Yesterday at 140 after the source log was removed. Javis retained the token categories for that day. Rust’s archive kept the amount and showed it as Unclassified. Rust groups the available All Time usage by token type. Retained All Time coverage and matched native window captures remain open.

## Separate Windows Dashboard date buttons

The Dashboard can keep its own date buttons or follow the buttons saved in Home. Switching back restores the previous Dashboard set. When the selected range disappears, the Dashboard tries Home’s saved default, then uses the first available date. Trends keeps its chart range separate, and Subscriptions hides the date buttons.

| Matched generated usage | Javis v0.109.0 | Rust |
| --- | ---: | ---: |
| Today | 260 | 260 |
| Yesterday | 140 | 140 |
| 30 days | 400 | 400 |

Both builds carried a selected date through a reorder, used the saved default when available, fell back to the first remaining button, kept the last independent button enabled, and restored the saved set after restart. The fixture also checked date buttons on Overview, Trends, and Subscriptions. Native matched screenshots remain on the visual checklist.

[Changing the default middle tab from Main](#windows-main-middle-date-tab)

## Separate Windows Dashboard Limits

The Dashboard uses the current Codex readings from local rollout logs. Its Limits card stays visible in a narrow window and its two settings are saved independently of Home. The card shows a pace marker when a live rolling window has a valid reset time.

~~~mermaid
flowchart LR
    Log["Local Codex quota reading"] --> Live{"Window still current?"}
    Live -->|Yes| Meter["Remaining and reset time"]
    Live -->|No| Empty["Empty card"]
    Meter --> Highlight{"Low-limit highlights enabled?"}
    Highlight -->|Under 20%| Warning["Show low or exhausted state"]
~~~

| Generated reading | Javis v0.109.0 | Rust |
| --- | --- | --- |
| 19.9% remaining | Low | Low |
| 20% remaining | Normal | Normal |
| 0% remaining | Exhausted | Exhausted |
| 99.5% remaining | Untouched | Untouched |
| Highlights off | Same remaining values | Same remaining values |
| Limits hidden after restart | Hidden | Hidden |

The Rust replay also checked expiry with Home hidden, quota collection when only Dashboard needed it, pausing collection when Dashboard changed tabs or was minimized, and recovery after restarting the collector.

Provider ordering, other providers’ live readings, and native screenshot, pointer, and keyboard checks stay on the visual checklist.

### Separate Windows Dashboard provider order

The Dashboard can show five-hour and weekly windows from Claude Code’s configured local status line alongside Codex. The card sorts by the lowest remaining quota unless you save a provider order. **Use automatic order** restores automatic sorting.

| Generated check | Javis v0.109.0 | Rust |
| --- | --- | --- |
| Codex has less quota remaining | Codex first | Codex first |
| Claude Code reading drops to 0% | Claude Code first | Claude Code first |
| Save Codex first | Codex first | Codex first |
| Restore automatic order | Claude Code first | Claude Code first |
| New readings arrive with the panel closed | Latest readings when shown | Latest readings when shown |
| Restart with a saved order | Saved order | Saved order |

The Windows replay also checked malformed, deleted, empty, stale and future-dated snapshots, and recovery after the configured directory was recreated. Both builds used generated readings. Native layout and providers beyond Codex and Claude Code remain on the visual checklist.

### Separate Windows Dashboard payment calendar

I compared a generated February 2028 with a monthly Codex plan, an annual Claude Code plan, a non-renewing plan and two top-ups on February 15. Both calendars showed the same marked dates and a February total of $165 USD.

| Date | Payments and coverage |
| --- | --- |
| February 15 | $5 USD and HK$156.00 HKD recorded top-ups |
| February 20 | Coverage ends with no payment |
| February 29 | $120 USD annual and $20 USD monthly projected charges |

The matched replay covered month and year navigation, selecting a marked day and clearing it, two payments on one day, projecting and recording the same charge before and after month roll, and moving a renewal to a new billing anchor. The February total includes projected charges. Cashflow and native layout captures remain on the visual checklist.

### Separate Windows Dashboard spend history

Amortized shows the monthly equivalent for overlapping subscription plans, plus recorded top-ups. Cashflow shows charges already paid and recorded top-ups. A balance observation does not add spend. Both use the same payment schedule as the calendar.

| Generated February 2028 | Javis v0.109.0 | Rust |
| --- | ---: | ---: |
| Amortized, February 15 | $85 USD | $85 USD |
| Cashflow, February 15 | $25 USD | $25 USD |
| February cashflow, checked on March 1 | $165 USD | $165 USD |
| All range for the generated plans | 49 months | 49 months |

The comparison checked six-month, twelve-month and All ranges, preserving the selected mode across tabs, and resetting after the separate window closed. The legend uses current service order, while stacks use the visible history. Native captures, multiple periods per saved plan and other billing sources remain open.

### Separate Windows Dashboard 2D Activity

In Overview, choose **2D** for a rolling year of local activity or **Live Flow** for the workspace and session view. The grid starts on a Sunday and ends on the current local day. Select **Tokens** or **Cost** to change the color scale, then select a recorded day to open its totals and tool breakdown.

| Generated usage | Javis v0.109.0 | Rust |
| --- | ---: | ---: |
| Previous day | 140 tokens · $0.00132 | 140 tokens · $0.00132 |
| Current day | 260 tokens · $0.00179 | 260 tokens · $0.00179 |
| Cells from 2025-12-28 through 2026-12-15 | 353 | 353 |
| Active days · daily token average | 2 · 200 | 2 · 200 |
| Displayed daily cost average | $0.0016 | $0.0016 |
| Peak caption, with higher usage before the grid | 1,140 tokens | 1,140 tokens |

The replay checked both color scales, selecting the first recorded day, changing the Overview period, returning to Live Flow, and reopening 2D with the saved metric after restart. The higher lifetime peak stays out of the grid's color scale. Rust tests cover the 370-day data window, a recorded zero, a missing day, partial pricing, and opening a day through AccessKit and restoring focus with Escape. The 3D view and device-scoped history came later. Matched native captures remain open.

### Separate Windows Dashboard 3D Activity

Choose **3D** in the separate Dashboard to show activity as a skyline. Tower height uses the largest value in the visible grid. Heat uses the daily history scale. **Top tool** uses the tool with the most tokens on that day, including when the metric is Cost.

| Generated history and interaction | Javis v0.109.0 | Rust |
| --- | --- | --- |
| Previous day | 140 tokens · Claude | 140 tokens · Claude |
| Current day | 260 tokens · Codex | 260 tokens · Codex |
| Default camera yaw and pitch | 0.26 · 0.54 rad | 0.26 · 0.54 rad |
| After a 32-point horizontal and 20-point vertical drag | 0.084 · 0.636 rad | 0.084 · 0.636 rad |
| After panning right and zooming in | 18 points · 1.15× | 18 points · 1.15× |

The replay checks day selection, returning to 3D from Flow and restarting with the saved metric. Camera and coloring return to their defaults after opening a new Dashboard window. The projection, pointer selection and ordinary wheel routing also have Rust tests. Animated camera easing and device-scoped history came later. Matched native captures remain open.

### Retained token categories in the separate Windows Dashboard

The Tokens bar uses category counts captured with local session totals. After removing a generated Claude Code log and restarting, I checked the same synthetic dates in both apps.

| Range after restart | Input | Cache read | Cache write | Output | Unclassified | Total |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Yesterday, both apps | 30 | 30 | 5 | 20 | 0 | 85 |
| Last 7 Days, both apps | 60 | 90 | 15 | 40 | 0 | 205 |
| Last 7 Days with an older Rust archive row | 60 | 90 | 15 | 40 | 40 | 245 |

The Tools bar still showed 50 Claude and 35 Codex tokens yesterday. Rust tests also cover a session whose categories change while its total stays the same, malformed optional counts, and the archive size limit. When optional counts make a day too large, the archive keeps the numeric usage totals and preserves other source profiles’ breakdowns wherever they fit.

### History summary in the separate Windows Dashboard

I opened the separate Dashboard in Javis v0.109.0 and Rust with the same generated Codex and Claude Code logs, model prices, and pinned Tokscale scanner. I started on Today and selected Yesterday. Both apps changed the range total from 490 to 210 tokens while the eight history values stayed the same. The table shows Javis’s card text and the underlying Rust values.

| History card | Javis v0.109.0 | Rust |
| --- | ---: | ---: |
| Total tokens | 2.7K | 2,700 |
| Estimated cost | $0.0208 | $0.02076 before display rounding |
| Active days | 3 | 3 |
| Current streak | 2 | 2 |
| Active time | 8m | 8 min |
| Peak-day tokens | 2K | 2,000 |
| Top model | `claude-sonnet-4-6` | `claude-sonnet-4-6` |
| Messages | 5 | 5 |

The oldest fixture day was 400 days back. Its 2,000 tokens still counted toward the total and peak, while the top model came from the last 370 calendar days. After I removed the 210-token log and restarted Rust, its available-log summary showed 2,490 tokens, two active days, and four messages. Native captures of the two Dashboard windows are still open.

### Attribution in the separate Windows Dashboard

I opened Javis v0.109.0 and Rust with the same generated Codex and Claude Code logs, local dates, prices, and Tokscale scanner. The matched fixture checked tool and model rows in Today, switched to Models and Cost, then opened Yesterday and Last 7 Days. Both apps divide each share by the entire date range.

| Date and metric | Row | Value | Share |
| --- | --- | ---: | ---: |
| Today tokens | Codex | 280 | 57.1% |
| Today tokens | Claude Code | 210 | 42.9% |
| Today cost | Codex | $0.0026 | 62.9% |
| Today cost | Claude Code | $0.0016 | 37.1% |
| Yesterday cost | Claude Sonnet 4.6 | $0.0016 | 100.0% |
| Last 7 Days cost | Claude Sonnet 4.6 | $0.0031 | 54.2% |
| Last 7 Days cost | GPT-5.4 | $0.0026 | 45.8% |

The Rust tests also check that unpriced usage clears cost shares and that retained tool counts survive when the period report no longer matches. Combining independently verified model and price rows across live and retained days, and matched native captures remain open. Opening sessions from a row came later.

### Work views in the separate Windows Dashboard

I ran Javis v0.109.0 and Rust with the same generated Codex and Claude Code logs, local dates, model prices, and Tokscale scanner. One Claude Code session had an 80-token reply yesterday and a 210-token reply today. The Today row showed 210 for that session, Yesterday showed 80, and Last 7 Days showed 290.

| Date | Codex tokens | Claude Code tokens | Total |
| --- | ---: | ---: | ---: |
| Today | 140 | 210 | 350 |
| Yesterday | 0 | 80 | 80 |
| Week | 140 | 290 | 430 |
| Last 7 Days | 140 | 290 | 430 |

The apps agreed on the session estimates and the two workspace totals in the fixture. Rust uses local workspace keys to keep different folders with the same name distinct. Mixed retained session attribution, a matched Running interaction replay, fleet device scoping, and side-by-side native captures remain open.

### Display mode in the separate Windows Dashboard

I switched between the three Display mode options in Javis v0.109.0 and Rust, then closed and reopened the Dashboard and restarted each app. Both started in Normal on a fresh profile and restored Desktop pinned from the saved settings. For Rust I also checked the Windows style bits and the Dashboard’s move lock on each transition.

| Mode | Topmost | Resize | Maximize | Move lock |
| --- | --- | --- | --- | --- |
| Normal window | Off | Enabled | Enabled | Off |
| Floating above apps | On | Enabled | Enabled | Off |
| Desktop pinned | Off | Disabled | Disabled | On |

The table records the Rust window state. Javis uses the same topmost, draggable, and resizable settings in its native window. A side-by-side check of the caption and background is still open.

### Background in the separate Windows Dashboard

I switched all six Background choices in Javis v0.109.0 and Rust on the same Windows host. Solid used an opaque fill in both apps. The other choices used the same 35 percent Dashboard tint for this fixture. Changing the Dashboard preference left the main app setting in place.

| Dashboard choice | Rust material on the test host | Dashboard tint alpha |
| --- | --- | ---: |
| Inherit from app | Acrylic | 89/255 |
| Solid | No system backdrop | 255/255 |
| Acrylic | Acrylic | 89/255 |
| Mica | Mica | 89/255 |
| Mica Alt | Mica Alt | 89/255 |
| Accent Blur | Accent policy, system backdrop cleared | 89/255 |

I checked Windows’s reported material type when switching out of Accent Blur to Mica, and reopened the Dashboard and restarted the app with Mica Alt selected. The test checked the saved preference, DWM attributes, and the renderer’s tint. Native side-by-side captures of the composited background remain open. [Windows backdrop types](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwm_systembackdrop_type)

## Live Flow in the separate Windows Dashboard

I used the same generated Codex and Claude Code logs on Windows with Javis v0.109.0 and Rust. Both apps showed the following device totals and link amounts in the separate Dashboard.

| Range | Device tokens | Tokens on each hop |
| --- | ---: | --- |
| Today | 350 | 210 and 140 |
| Yesterday | 80 | 80 |
| Last 7 Days | 430 | 290 and 140 |

The 290-token route includes 80 from the previous day in the same Claude Code session. Both apps restored the staggered animation and hover preferences after restart. A separate Rust test checked one session split across two workspaces with 30 and 70 tokens on the corresponding links. The scanner gives a session timestamp for the range, so neither workspace link pulses when the current workspace is ambiguous. Yesterday shows the recorded routes without today's activity.

Native cards, keyboard and pointer behavior, animation, and multi-device Live Flow still need side-by-side checks. The replay did not include a live session carried over from the previous day before it records new usage.

## Live Flow card layout

I compared the separate Dashboard with the same 350-token Codex and Claude Code fixture in both apps. Each layout had one device, two workspaces, and two sessions.

| Window | Javis canvas | Rust canvas | Javis lane gap | Rust lane gap |
| --- | ---: | ---: | ---: | ---: |
| 760 × 640 | 674.0 × 214.0 | 674.0 × 214.0 | 24.0 | 24.0 |
| 1120 × 760 | 659.7 × 214.0 | 659.7 × 214.0 | 47.0 | 47.0 |
| 1440 × 840 | 831.5 × 214.0 | 831.5 × 214.0 | 60.0 | 60.0 |

Dimensions are in logical pixels at 100% scaling. The replay checks the allocated card dimensions and the lane spacing. Light and Dark window captures, scroll clipping, keyboard traversal, and pointer behavior still need a side-by-side check.

## Work and Attribution panel layout

I used the same 350-token Codex and Claude Code fixture in both apps. Work and Attribution follow History Summary at all three sizes.

| Window | Arrangement | Javis panel width | Rust panel width | Gap |
| --- | --- | ---: | ---: | ---: |
| 760 × 640 | Stacked | 716 | 716 | 14 |
| 1120 × 760 | Two columns | 531 | 531 | 14 |
| 1440 × 840 | Two columns | 661 | 661 | 14 |

Measurements are in logical pixels at 100% scaling. The replay checks panel widths, their arrangement, and their order after the summary. Their vertical position in the window differed by 1.9 to 6.6 pixels. Native row rendering, scrolling, and drawer focus remain open.

## Dashboard Settings popover

I compared the separate Dashboard with the same generated Codex and Claude Code usage at matching window sizes and 100% scaling. In both apps the Settings and provider-order pages aligned with the Settings trigger and opened 8 logical pixels below it.

| Window | Page | Javis width × height | Rust width × height |
| --- | --- | ---: | ---: |
| 760 × 640 | Settings | 320.0 × 565.5 | 320.0 × 572.0 |
| 760 × 640 | Provider order | 320.0 × 182.4 | 320.5 × 186.0 |
| 1120 × 760 | Settings | 320.0 × 565.5 | 320.0 × 572.0 |
| 1120 × 760 | Provider order | 320.0 × 182.4 | 320.5 × 186.0 |

The header position and popover heights still differ. Rust tests covered nested selectors, caption clicks, and keyboard provider order. The native header, focus, and scroll comparison remains open.

## Separate Windows Dashboard header

I compared Overview, Trends, Subscriptions, and the return to Overview in both apps with the same generated Codex and Claude Code usage at 100% scaling. Both apps kept the date group in place while its controls were hidden in Subscriptions.

| Window | Date group width Javis / Rust | View tabs width Javis / Rust | Settings x Javis / Rust | Largest measured difference |
| --- | ---: | ---: | ---: | ---: |
| 760 × 640 | 315.31 / 316.69 | 234.69 / 233.31 | 648 / 648 | 1.38 px |
| 1120 × 760 | 360.55 / 357.56 | 234.69 / 233.31 | 1008 / 1008 | 2.99 px |
| 1440 × 840 | 360.55 / 357.56 | 234.69 / 233.31 | 1298 / 1298 | 2.99 px |

Positions and sizes are in logical pixels. The measured regions are the Sigma mark, date group, tab group, and Settings button. The native title bar, drag and resize behavior, and matched Light and Dark captures are still open.

## Windows Dashboard frame

The separate Dashboard now uses its in-app header. Both apps kept the selected display mode after restarting.

| Mode | Topmost | Resizable | Move lock |
| --- | --- | --- | --- |
| Normal | No | Yes | No |
| Floating | Yes | Yes | No |
| Desktop | No | No | Yes |

I compared Overview, Trends, Subscriptions, and the return to Overview in both apps with the same generated Codex and Claude Code usage at 100% scaling. Both apps kept the date group in place while its controls were hidden in Subscriptions.

| Window | Date group width Javis / Rust | View tabs width Javis / Rust | Settings x Javis / Rust | Largest measured difference |
| --- | ---: | ---: | ---: | ---: |
| 760 × 640 | 315.31 / 316.69 | 234.69 / 233.31 | 648 / 648 | 1.38 px |
| 1120 × 760 | 360.55 / 357.56 | 234.69 / 233.31 | 1008 / 1008 | 2.99 px |
| 1440 × 840 | 360.55 / 357.56 | 234.69 / 233.31 | 1298 / 1298 | 2.99 px |

The Rust tests covered the caption, protected button groups, all eight resize regions, and the Desktop resize lock. The isolated run checked native Rust window styles through mode changes and reopening. Physical drag, Alt+F4, taskbar placement, mixed-DPI behavior, and matched Light and Dark captures remain open.

## Windows Dashboard drawer

Selecting a session, group, workspace, device, tool, or model opens its details in a drawer over the Dashboard. [What opens in the drawer](WINDOWS_DASHBOARD.md)

I opened the same running Codex session in both apps, in Dark at 1180 × 900 and 100% scaling with the same generated usage. Javis ran v0.109.0. Both drawers show 770.8K tokens, $4.5712, 75% of the context window in use, and the same three token shares.

| Javis v0.109.0 | Rust |
| --- | --- |
| ![Javis Dashboard with a session open in the drawer](assets/windows-matched/dashboard-drawer-javis.jpg) | ![Rust Dashboard with the same session open in the drawer](assets/windows-matched/dashboard-drawer-rust.jpg) |

These parts of the drawer are still different:

- The drawer has a plain background with a fainter outline. Javis blurs the page behind it.
- In these captures Rust has no icons beside **Tokens** and **Cost**. It has them now.
- Rust writes **This device** where Javis writes the computer’s name.

## Windows Dashboard Overview

Overview shows the period's total, the live velocity, and a stage that switches between **Live Flow**, **3D**, and **2D**. [How Overview works](WINDOWS_DASHBOARD.md)

I used the same generated usage in both apps, in Dark at 1180 × 900 and 100% scaling. Javis ran v0.109.0. Both show 1,925,800 tokens, $10.23, 48 messages, a 15% cache hit, and 10 sessions in three workspaces. The sessions leave out two automatic Codex reviews, which ran in the background.

| Stage | Javis v0.109.0 | Rust |
| --- | --- | --- |
| Live Flow | ![Javis Dashboard Overview with Live Flow](assets/windows-matched/dashboard-live-flow-javis.jpg) | ![Rust Dashboard Overview with Live Flow](assets/windows-matched/dashboard-live-flow-rust.jpg) |
| 3D | ![Javis Dashboard Overview with a year of activity in 3D](assets/windows-matched/dashboard-activity-3d-javis.jpg) | ![Rust Dashboard Overview with a year of activity in 3D](assets/windows-matched/dashboard-activity-3d-rust.jpg) |

These parts are still different:

- Active cards in Live Flow have a fainter outline. Javis adds a soft glow around them.
- Rust writes **≈** before the cost of a workspace with unpriced tokens, and **—** for a session without any price. Javis shows $0.0000 there.
- An information icon beside **Total cost** says that some tokens have no price.
- In these captures Rust writes **Claude Code** where Javis writes **Claude**. It writes **Claude** now.
- The selected tab of a switch has no outline.
- The cards are up to five pixels higher or lower.

The **Limits** card isn't part of this comparison. Only the Rust fixture had limits.

## Dashboard 3D camera motion

I checked 3D Activity with the same generated Codex and Claude Code history. Both apps kept the camera when I switched to Flow and came back. The fixture also covers the token and cost modes, the tool legend, opening a day, and restarting.

Reset from the same starting camera produced these values in the pinned Javis controller and the Windows Rust replay.

| Camera value | Javis first step | Rust first step | Resting value |
| --- | ---: | ---: | ---: |
| Yaw | 0.11794 | 0.11794 | 0.26000 |
| Pitch | 0.61749 | 0.61749 | 0.54000 |
| Zoom | 1.12108 | 1.12108 | 1.00000 |
| Horizontal pan | 14.52917 | 14.52917 | 0.00000 |
| Vertical pan | 0.00000 | 0.00000 | 0.00000 |

The first step uses 16 ms in both implementations. Yaw and pitch are in radians. Pan is in logical pixels. The Rust replay sent the zoom and Reset commands and observed no further camera samples for 300 ms after they settled.

The Rust tests covered fast and slow orbit release, fixed-time easing, pan, the camera position after reduced motion takes effect, and Reset after idle. The reduced-motion path follows the Windows animation setting. I used the same 65 × 28 pixel drag in both Windows Dashboard windows. Both apps orbited and returned to yaw 0.26, pitch 0.54, and zoom 1.00 after a double-click Reset. Rust turned farther before Reset. Event timing and the difference in the amount of rotation are tracked in [#399](https://github.com/The-Minion-oOo/token-monitor-rust/issues/399).

The captures use the same generated Day totals, the default camera position, and a 1120 × 760 window at 100% scaling. The Activity controls and surrounding panels still differ.

| Theme | Javis v0.109.0 | Rust |
| --- | --- | --- |
| Dark | [Window capture](assets/windows-matched/dashboard-camera-javis-dark.jpg) | [Window capture](assets/windows-matched/dashboard-camera-rust-dark.jpg) |
| Light | [Window capture](assets/windows-matched/dashboard-camera-javis-light.jpg) | [Window capture](assets/windows-matched/dashboard-camera-rust-light.jpg) |

## Dashboard 3D orbit release timing

I checked the same 32 × 20 logical-point drag in the Javis controller and the Rust input test. At release both cameras were at yaw 0.08400 and pitch 0.63600. The comparison uses a 16 ms first animation step and 16.667 ms between subsequent steps. Angles are in radians.

| Time since the last move | Javis resting yaw and pitch | Rust resting yaw and pitch |
| --- | ---: | ---: |
| 55 ms | −0.37480, 0.86242 | −0.37480, 0.86242 |
| 56 ms | 0.08400, 0.63600 | 0.08400, 0.63600 |

The Rust tests also cover a move and release processed in one frame, Windows message time wrapping, repeated coordinates, capture loss, a subsequent press, and mixed touch input.

I also ran one native 65 × 28 pixel drag in each app at 1120 × 760 and 100% scaling. Both coasted and returned to yaw 0.26, pitch 0.54, and zoom 1.00 after Reset. The settled angles differed in the native run. Javis ended at −1.05714 and 1.00081. Rust ended at −1.01942 and 0.98798. The native inputs used system timing. The controlled replay above used the same timestamps and animation intervals.

[Javis native release](assets/windows-matched/dashboard-pointer-javis-release.jpg) · [Rust native release](assets/windows-matched/dashboard-pointer-rust-release.jpg)

Rust native capture EXE SHA-256 `9519b4882ea999131a6ea25665fa3abb6c8fc98a7dbf203780438cb842eebc6f`.

## Dashboard device scopes

I used a generated local collector and two synthetic peers with the same display name. I compared the pinned Javis Dashboard model with the Windows app against a hosted Hub and a connected Hub.

| Scope and range | Javis Dashboard model | Rust with hosted Hub |
| --- | ---: | ---: |
| All devices Today | 2,350 | 2,350 |
| First peer Today | 730 | 730 |
| First peer This Month | 930 | 930 |
| First peer All Time | 1,530 | 1,530 |
| Second peer Today | 1,270 | 1,270 |

The connected Hub replay had a separate host with 350 tokens. All devices showed 2,700. Removing the selected second peer returned the Dashboard to All devices.

The reported price was $0.25 for the first peer. The second peer did not send a price. Rust kept it unavailable and retained the known tool counts for the ribbon.

For both Day and Month, the all-device total became unavailable at a nonzero peer's expiry until the Hub published again. The saved-profile replay also counted the local producer once, kept the selected peer by ID when its row moved, cleared its figures during a reconnect, and restored fresh figures in the same scope.

The Rust picker lists the supplied peer names and exact counts. Javis displays device IDs and shares. The remaining scoped Overview panels, retained history, derived ranges, and Trends stay open.

The Windows captures used Day, Dark, the same 2,350-token fixture, and 1120 × 760 windows at 100% scaling.

[Javis device picker](assets/windows-matched/dashboard-device-picker-javis.jpg) · [Rust device picker](assets/windows-matched/dashboard-device-picker-rust.jpg)

## Dashboard device history

I used the same generated retained days and live Today row for a selected device in both apps. Rust used a hosted Rust Hub, a connected Rust Hub, and a connected Javis Hub. The Javis comparison used the pinned Dashboard date-range code.

| Range | Javis tokens | Rust tokens | Cost in both |
| --- | ---: | ---: | ---: |
| Yesterday | 80 | 80 | $0.25 |
| Week | 100 | 100 | $0.25 |
| Last 7 Days | 280 | 280 | $1.00 |
| Last 30 Days | 305 | 305 | $1.25 |

Switching to a second peer with History disabled left the period unavailable. The Rust tests covered a retained day overlapping live Today, a producer's midnight and daylight-saving change, and a producer clock change without a new History revision.

The hosted All devices replay kept 290 Yesterday tokens and the same price (USD 0.25135) with a verified idle peer. All 290 tokens had prices. Disabling History for that peer made the derived total unavailable.

Device-scoped Trends came later.

## Dashboard device Trends

I compared the Windows chart and daily ledger with the pinned Javis Dashboard using generated days. The same device checks passed with a hosted Rust Hub and a connected Javis Hub.

| Retained Today row | Tokens in both |
| --- | ---: |
| Selected device | 100 |
| Selected Codex series | 60 |
| Selected model series | 70 |
| All devices | 650 |

The first peer's retained Today row reported $1.00. The second peer's Today cost stayed unavailable. The replay checked the missing day, the recorded zero, the future producer date, and the selected tool when switching to This device and back.

When a day has a token total without model attribution, the model-filtered view leaves a gap.

The chart uses retained History. The newer live Today figure remains in Overview. Matched native captures are still open.

Rust keeps the existing 370-day All window. When selected-series attribution is incomplete, Rust leaves that day unavailable while Javis sums the rows it has. Matched captures and a longer All window remain open.

## Dashboard Trends toolbar

Javis places the graph, metric, series filter, and date range in the chart card. The separate Windows Dashboard now uses the same order in both local and device Trends. The date range moves as a group when the row narrows.

The Rust layout tests checked Light and Dark at 900, 600, and 425 logical points, including 20-point text at the narrowest size. The device replay checked the chart and ledger using a hosted Rust Hub and a connected Javis Hub. Changing the toolbar kept the selected device at 100 retained tokens, the selected tool at 60, the selected model at 70, and All devices at 650.

I captured both apps in Light at 900 × 704 and 720 × 704 with the same 30-day fixture. Both charts showed 34.0K Claude Code tokens and 17.5K Codex tokens. At the wider size both toolbars fit on one row. At the narrower size both date groups moved together onto a second row.

Rust keeps its calendar Week control in the date group. I selected it in the narrow window and checked that the chart and ledger updated. Chart colors, axis labels, ledger formatting, and the extra Rust caption controls differed then. Trends has no Week range any more. [Current captures](#windows-dashboard-trends-daily-breakdown)

![Javis Trends at 900 by 704 with the generated 30-day fixture](assets/windows-matched/dashboard-trends-toolbar-javis-wide.jpg)

![Rust Trends at 900 by 704 with the same generated 30-day fixture](assets/windows-matched/dashboard-trends-toolbar-rust-wide.jpg)

![Javis Trends at 720 by 704 with the date controls on a second row](assets/windows-matched/dashboard-trends-toolbar-javis-narrow.jpg)

![Rust Trends at 720 by 704 with the date controls and Week on a second row](assets/windows-matched/dashboard-trends-toolbar-rust-narrow.jpg)

## Windows Dashboard Trends daily breakdown

The daily breakdown lists each day with its top tool or model, tokens, cost, and change from the day before. Selecting a day opens its tools or models in the drawer. [How Trends works](WINDOWS_DASHBOARD.md)

I compared 30 days by tool in Dark at 1180 × 900 and 100% scaling with the same generated usage. Javis ran v0.109.0.

| Javis v0.109.0 | Rust |
| --- | --- |
| ![Javis Trends with the daily breakdown](assets/windows-matched/dashboard-ledger-javis.jpg) | ![Rust Trends with the daily breakdown](assets/windows-matched/dashboard-ledger-rust.jpg) |

Both charts show 5.8M Codex tokens (58.1%) and 4.2M Claude Code tokens (41.9%). The eight days in view have the same top tool, tokens, cost, and change.

These parts are still different:

- Rust puts ≈ before the cost of a day when some of its tokens have no price. Javis shows the same amount without a mark.
- In these captures Rust writes Codex and Claude Code, and it writes Claude now. Javis writes codex and claude in the legend and Claude in the breakdown.
- The last visible day fades out at the bottom of the list.
- Text in the header, buttons, and column titles is lighter, so the button groups are a few pixels narrower.
- The window buttons in the header have no background, and their icons are larger.

## Windows Dashboard caption controls

I compared both Dashboard windows in Light at 900 × 704 using the same generated 490-token Today fixture. Rust now shows one set of caption controls. Double-clicking the title bar maximized the Dashboard to 2560 × 1392 and restored it to 900 × 704. Dragging its right edge resized it to 840 × 704. Alt+F4 closed the Dashboard while Home stayed open.

![Rust Dashboard with one caption at 900 by 704](assets/windows-matched/dashboard-caption-rust.jpg)

![Javis Dashboard caption at the same size](assets/windows-matched/dashboard-caption-javis.jpg)

## Windows project row layout

I compared Today in Light at 900 × 700 and Dark at 340 × 550. Both apps showed 525 tokens across the same three projects, with rows of 210, 175, and 140 tokens. The folder and name sit on the left. Counts appear above cost on the right, and each bar is scaled to the largest project. Rust shows No pricing available for the Codex row whose pricing is unknown.

I typed h in Rust Projects, saw one matching row, tabbed to it, and opened its 175-token details with Enter. The Rust test fixture also checks a 60/40 two-tool split and a half-length bar. Date controls, summary styling, and the footer still differ.

![Rust Projects rows in Light at 900 by 700](assets/windows-matched/projects-rows-rust-light-wide.jpg)

![Javis Projects rows in Light at the same size](assets/windows-matched/projects-rows-javis-light-wide.jpg)

![Rust Projects rows in Dark at 340 by 550](assets/windows-matched/projects-rows-rust-dark-compact.jpg)

![Javis Projects rows in Dark at the same size](assets/windows-matched/projects-rows-javis-dark-compact.jpg)

## Windows Projects date and search controls

I compared both apps in Light at 900 × 700 and Dark at 340 × 550 using the same generated history. The headers show Day, Month, and Total on the right. Both apps reported 525 on Day, 735 on Month, and 945 on Total. The wide captures show Total and the compact captures show Month.

In compact Rust Projects, selecting Month again opened the five middle ranges. Opening Search projects focused its input. Entering h, opening Settings, and returning kept the query and the 735-token Month total. Typing ha narrowed the list to the 175-token half-size project. The Project summary, search affordance, caption, and footer still differ.

![Rust Projects Total in Light at 900 by 700](assets/windows-matched/projects-controls-rust-light-wide.jpg)

![Javis Projects Total in Light at the same size](assets/windows-matched/projects-controls-javis-light-wide.jpg)

![Rust Projects Month in Dark at 340 by 550](assets/windows-matched/projects-controls-rust-dark-compact.jpg)

![Javis Projects Month in Dark at the same size](assets/windows-matched/projects-controls-javis-dark-compact.jpg)

## Windows project period estimate

I replayed 3,160 generated sessions with the same custom prices. Today matched Javis at 28,000 tokens, $0.2304 USD, and zero unpriced tokens. The Rust replay also checked Last 7 days, Month, and Last 30 days. Scanner fixtures cover explicit free LM Studio usage, missing prices, and priced Unassigned usage.

I compared the same 525-token Projects Day in Light at 900 × 700 and Dark at 340 × 550. Rust displayed $0.00418 USD and Javis displayed $0.0042 at its usual precision. Filtering Rust to the 175-token half-size project left the period headline at 525 tokens and $0.00418 USD.

![Rust Projects estimate in Light at 900 by 700](assets/windows-matched/projects-headline-rust-light-wide.jpg)

![Javis Projects estimate in Light at the same size](assets/windows-matched/projects-headline-javis-light-wide.jpg)

![Rust Projects estimate in Dark at 340 by 550](assets/windows-matched/projects-headline-rust-dark-compact.jpg)

![Javis Projects estimate in Dark at the same size](assets/windows-matched/projects-headline-javis-dark-compact.jpg)

## Windows inline project details

I opened the same generated project in Rust and Javis v0.109.0 with Day selected. The captures use one display at 900 × 700 in Light and 340 × 550 in Dark.

Both apps showed 665 tokens across three projects. Tools showed 350 tokens from Claude for the selected project. Models showed Daily Claude at 210 tokens (60%) and Wide Claude at 140 tokens (40%). The 175-token project filled half the longest bar. Rust displayed the $0.00522 period estimate and Javis rounded it to $0.0052.

Rust shows the breakdown below the row and remembers the Tools or Models selection. The keyboard test switches away from a tall breakdown and checks that the focused project stays visible after the switch and after a refresh that moves the row. The captures show differences in theme colors, search placement, and the footer.

| Window | Rust | Javis v0.109.0 |
| --- | --- | --- |
| Light, 900 × 700 | [Models](assets/windows-matched/projects-details-rust-light-wide.jpg) | [Models](assets/windows-matched/projects-details-javis-light-wide.jpg) |
| Dark, 340 × 550 | [Models](assets/windows-matched/projects-details-rust-dark-compact.jpg) | [Models](assets/windows-matched/projects-details-javis-dark-compact.jpg) |

## Windows Sessions search and sort controls

I opened Total in both apps with the same generated Codex and Claude Code sessions. Both showed 630 tokens. Newest put the 290-token Inventory slot review first. Most tokens moved the 340-token Warehouse count audit first. Searching for `wa` kept the Warehouse result and the 630-token period total.

Rust puts search and sort beside the period cost. I cleared the query with Escape and pressed Escape again to close the field. Windows focus returned to the Search sessions button. The captures show where the apps still differ in date placement, row spacing, secondary text, and Dark appearance.

| Window | Rust | Javis v0.109.0 |
| --- | --- | --- |
| Light, 900 × 700, Most tokens | [Search result](assets/windows-matched/sessions-toolbar-rust-light-wide.jpg) | [Search result](assets/windows-matched/sessions-toolbar-javis-light-wide.jpg) |
| Dark, 340 × 390, Newest | [Search result](assets/windows-matched/sessions-toolbar-rust-dark-compact.jpg) | [Search result](assets/windows-matched/sessions-toolbar-javis-dark-compact.jpg) |

## Windows Sessions row layout and focus

Each row shows the logo of its tool. The logos under the list show the sessions of one tool, and a second press shows all of them again.

I used the same two generated sessions on the same display with Total selected. Both apps showed 630 tokens. The 340-token Codex session showed two calls and 11% cache share. The 290-token Claude Code session showed two calls and 40% cache share. With Most tokens selected, the Codex bar filled the track and the Claude Code bar filled about 85%.

In the compact view, searching for `wa` kept the 340-token result and the 630-token total. In Rust, I opened that result and pressed Escape. Windows reported keyboard focus on Warehouse count audit again. The regression test also moves a session below the viewport before returning from details.

At the time, only Javis showed a generation rate and a context meter. Rust has both now. [Current captures](#windows-sessions-details)

| Window | Rust | Javis v0.109.0 |
| --- | --- | --- |
| Light, 900 × 700, unfiltered | [Sessions rows](assets/windows-matched/sessions-rows-rust-light-wide.jpg) | [Sessions rows](assets/windows-matched/sessions-rows-javis-light-wide.jpg) |
| Dark, 340 × 390, filtered | [Sessions rows](assets/windows-matched/sessions-rows-rust-dark-compact.jpg) | [Sessions rows](assets/windows-matched/sessions-rows-javis-dark-compact.jpg) |

## Late Claude Code process registry

I opened Day in both apps at 900 × 700 with Light selected and the same generated 290-token Claude Code session. The Windows process registry was absent when Sessions opened. The replay created a Waiting record after the transcript was already visible and checked renewal for 32 seconds. [Replay](../benchmarks/windows_claude_process_activity.py)

Both apps showed Running from the transcript, switched to Waiting when the record appeared, and then showed Idle when the valid record changed. A record with a different creation time returned the row to Running. Restoring the process identity brought back Waiting. Exiting the test process returned to Running even with its record still on disk. The generated transcript and token total stayed the same throughout.

Rust shows Waiting below the model. Javis uses a colored indicator beside the session title and renders its own window material.

| Rust | Javis v0.109.0 |
| --- | --- |
| [Waiting window](assets/windows-matched/claude-registry-rust-wide.jpg) | [Waiting window](assets/windows-matched/claude-registry-javis-wide.jpg) |

## Claude Code activity before usage

I opened Home and Sessions on Day in both apps at 900 × 700 in Light mode. The same generated Claude Code session accounted for 290 tokens. A second local test process reported Waiting before it had any usage. Both apps added one temporary row and kept the recorded total at 290 tokens. Rust shows a dash for the unmeasured row, and Javis shows zero. [Replay](../benchmarks/windows_claude_process_activity.py)

The temporary row stayed Waiting through a 32-second renewal check. Both apps removed it when its state changed to Idle and again when the running process exited. When the same session produced its first 65-token reply, both apps replaced the temporary row with one recorded row and showed 355 tokens. The recorded session remained after the process exited.

| View | Rust | Javis v0.109.0 |
| --- | --- | --- |
| Home | [Temporary row](assets/windows-matched/claude-before-usage-rust-home.jpg) | [Temporary row](assets/windows-matched/claude-before-usage-javis-home.jpg) |
| Sessions | [Temporary row](assets/windows-matched/claude-before-usage-rust-sessions.jpg) | [Temporary row](assets/windows-matched/claude-before-usage-javis-sessions.jpg) |

## Claude Code transcripts before usage

I opened the same generated Waiting session in both apps at 900 × 700 in Light mode with Day selected. Both showed that the local transcript was missing. I then added a matching transcript with the title **Inventory aisle review**, one generated prompt, and no recorded replies. [Replay](../benchmarks/windows_claude_process_activity.py)

Both Home windows showed the saved title and 290 recorded tokens. Rust also showed that title in Sessions and updated the open detail to **No recorded replies yet**. Javis showed its empty detail after reopening the row. When the first recorded reply arrived, both apps showed 355 tokens and kept the recorded session after the test process exited.

| View | Rust | Javis v0.109.0 |
| --- | --- | --- |
| Empty detail | [Window capture](assets/windows-matched/claude-before-reply-rust-detail.jpg) | [Window capture](assets/windows-matched/claude-before-reply-javis-detail.jpg) |
| Home with the saved title | [Window capture](assets/windows-matched/claude-before-reply-rust-home.jpg) | [Window capture](assets/windows-matched/claude-before-reply-javis-home.jpg) |

### Reminders in Claude Code prompts

Claude Code and its editor extensions put reminders and the open file into the message of a prompt. Rust leaves out those parts and shows the text I typed. Javis v0.114.0 leaves out the whole prompt when one of its text parts starts with a reminder, so its replies move to the prompt before it. The open file stays part of the text. I read this in its source and tested Rust with generated logs. I kept this difference on purpose. A command that follows typed text also leaves that text in place.

Codex sometimes writes a token count without usage between a tool and the next reply. Rust still names the tool under that reply, while Javis v0.114.0 drops it.

## Windows session reply token and price layout

Both Windows apps opened the same generated Claude Code prompt on Today in Light and Dark at 340 × 550 and 900 × 700 with 100% scaling. Both showed 130 and 160 tokens, with the same input, output, and cache counts. The two replies had the same $0.001612 session estimate before formatting.

| Reply | Input | Output | Cache read | Cache write | Rust estimate | Javis display |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 75 | 35 | 12 | 8 | $0.000912 | $0.0007 |
| 2 | 55 | 25 | 80 | 0 | $0.000700 | $0.0009 |

Rust applies the configured rate for each category. Javis divides the supplied session estimate by each reply's share of tokens and displays four decimal places. The fixture used $4 input, $16 output, $1 cache read, and $5 cache write per million tokens. [Javis session pricing](https://github.com/Javis603/token-monitor/blob/v0.109.0/src/shared/sessionDetail.js)

Rust places the total and price along the right edge. When the breakdown and price need more room, Rust places the breakdown on its own line. Rust shows the model and reply time. Javis uses tighter spacing and wraps the long tool list in the compact window.

For the live check, a third generated reply added 65 tokens. Both apps reported 355 tokens and returned the same three reply records. In Rust, the expanded prompt stayed open and Back kept keyboard focus. Enter returned focus to the session row.

| Window | Rust | Javis v0.109.0 |
| --- | --- | --- |
| Compact Light | [Rust](assets/windows-matched/session-reply-rust-compact-light.jpg) | [Javis](assets/windows-matched/session-reply-javis-compact-light.jpg) |
| Compact Dark | [Rust](assets/windows-matched/session-reply-rust-compact-dark.jpg) | [Javis](assets/windows-matched/session-reply-javis-compact-dark.jpg) |
| Wide Light | [Rust](assets/windows-matched/session-reply-rust-wide-light.jpg) | [Javis](assets/windows-matched/session-reply-javis-wide-light.jpg) |
| Wide Dark | [Rust](assets/windows-matched/session-reply-rust-wide-dark.jpg) | [Javis](assets/windows-matched/session-reply-javis-wide-dark.jpg) |

## Windows session detail spacing

Both Windows apps opened the same generated Claude Code conversation on Today in Light and Dark at 340 × 550 and 900 × 700 at 100% scaling. The two replies showed 130 and 160 tokens and the same category totals in both apps. [Reply pricing comparison](#windows-session-reply-token-and-price-layout)

Rust now places prompt sort at the right edge of the header and uses less vertical space between replies. The prompt remains a named button and shows its expanded state to accessibility tools. A pointer click collapsed and reopened it. Tab reached the prompt and Enter expanded it. Escape returned focus to the session in the list. The Copy ID test verified the exact conversation ID.

A third generated reply brought both apps to 355 tokens. Rust showed the new reply in the open prompt and kept focus on Back. The all-dates totals control and recorded-token summary still add two lines above the Rust prompt list. Javis uses tighter spacing below the device label.

| Window | Rust | Javis v0.109.0 |
| --- | --- | --- |
| Compact Light | [Rust](assets/windows-matched/session-spacing-rust-compact-light.jpg) | [Javis](assets/windows-matched/session-spacing-javis-compact-light.jpg) |
| Compact Dark | [Rust](assets/windows-matched/session-spacing-rust-compact-dark.jpg) | [Javis](assets/windows-matched/session-spacing-javis-compact-dark.jpg) |
| Wide Light | [Rust](assets/windows-matched/session-spacing-rust-wide-light.jpg) | [Javis](assets/windows-matched/session-spacing-javis-wide-light.jpg) |
| Wide Dark | [Rust](assets/windows-matched/session-spacing-rust-wide-dark.jpg) | [Javis](assets/windows-matched/session-spacing-javis-wide-dark.jpg) |

## Windows session totals disclosure

Both Windows apps opened the same generated Claude Code conversation on Today in Light and Dark at 340 × 550 and 900 × 700 at 100% scaling. Both showed 130- and 160-token replies for a total of 290 tokens.

Rust puts the selected date range and the all-dates breakdown under **This device · Session totals**, above the prompt list. Javis shows the device label there. In Rust, Tab focused the disclosure, and Enter showed the 290 recorded tokens for Today and the all-dates categories. A third reply brought both apps to 355 tokens. The open Rust summary updated and kept keyboard focus. Enter closed it again.

The date-range test verified a measured zero, mixed available and unavailable replies, a reply outside the selected day, and a day with no recorded replies. The partial-usage note stays visible when the summary is closed.

| Window | Rust | Javis v0.109.0 |
| --- | --- | --- |
| Compact Light | [Rust](assets/windows-matched/session-summary-rust-compact-light.jpg) | [Javis](assets/windows-matched/session-summary-javis-compact-light.jpg) |
| Compact Dark | [Rust](assets/windows-matched/session-summary-rust-compact-dark.jpg) | [Javis](assets/windows-matched/session-summary-javis-compact-dark.jpg) |
| Wide Light | [Rust](assets/windows-matched/session-summary-rust-wide-light.jpg) | [Javis](assets/windows-matched/session-summary-javis-wide-light.jpg) |
| Wide Dark | [Rust](assets/windows-matched/session-summary-rust-wide-dark.jpg) | [Javis](assets/windows-matched/session-summary-javis-wide-dark.jpg) |

## Windows Sessions details

Each row now has the latest model with its reasoning effort, the time, calls, cache hits, and output speed. Active sessions show how much of their context window is used. Subagents share a row with the session that started them, and Codex’s automatic reviews have one row. [How to read the list](WINDOWS_SESSIONS.md)

I compared both apps in Light and Dark at 480 × 900 and 100% scaling with the same generated usage. Javis ran v0.109.0. Both windows had an opaque background. Each capture used a new copy of the usage, so the times can differ by a minute.

| | Javis v0.109.0 | Rust |
| --- | --- | --- |
| Day, Light | ![Javis Sessions list in Light mode](assets/windows-matched/sessions-details-javis.jpg) | ![Rust Sessions list in Light mode](assets/windows-matched/sessions-details-rust.jpg) |
| Day, Dark | ![Javis Sessions list in Dark mode](assets/windows-matched/sessions-details-javis-dark.jpg) | ![Rust Sessions list in Dark mode](assets/windows-matched/sessions-details-rust-dark.jpg) |

Both lists show 1,925,800 tokens and $10.23, with the same tokens, calls, and speed in each row.

These parts are still different:

- Rust gives the number of tokens without a price beside the total and leaves the price of such a row empty. Javis shows $0.0000.
- The selected tool filter has a filled background in Rust. In Javis only its color changes.
- Rows are one pixel taller.
- The last visible row fades out at the bottom of the list. Javis cuts it off.
- In Light, the 75% context reading is a darker yellow so it stays readable.
- The latest automatic review shows 9,700 tokens, where Javis shortens it to 9.7K.
- Rust sorts by the time of the last usage. Javis takes the last line of the transcript, which Codex writes a few seconds later when a task ends. Two sessions used within those seconds can be in the opposite order.

## Windows taskbar visibility

Both apps offer **Hide taskbar icon** in the Tray section. The Windows captures use the same generated profile, Light theme, and 760 × 760 window at 100% scaling.

Both settings started off, retained the enabled value after restarting, and retained the disabled value after another restart. Rust reopened Home through the scripted action used by the tray menu and displayed the same 290 tokens. Rust keeps the main taskbar entry available when the tray icon cannot be registered. The native taskbar button and the tray click itself are still open for verification. The setting isn't shown with the tray icon off or in tray-only mode, as in Javis.

| Setting | Rust | Javis v0.109.0 |
| --- | --- | --- |
| Off | [Rust](assets/windows-matched/taskbar-visibility-rust-shown.jpg) | [Javis](assets/windows-matched/taskbar-visibility-javis-shown.jpg) |
| On after restart | [Rust](assets/windows-matched/taskbar-visibility-rust-hidden.jpg) | [Javis](assets/windows-matched/taskbar-visibility-javis-hidden.jpg) |

## Windows compact token total

I used the same generated Claude Code usage in both apps on Windows with Today selected, a 760 × 760 window, 100% scaling, and Light theme. Both apps showed 12,340 tokens with the option off. Turning it on added **≈ 12.3K** beside the exact count. I saved the Rust Appearance setting and restarted with the same profile. Home retained both numbers.

Tests cover totals below the selected unit, Western and localized units, and narrow layouts that wrap the compact figure below the exact count. The separate **Compact detail tokens** setting controls the figures inside detail views.

| Option | Rust | Javis v0.109.0 |
| --- | --- | --- |
| On | ![Rust Home showing 12,340 and approximately 12.3K](assets/windows-matched/compact-total-rust-on.jpg) | [Home with compact total](assets/windows-matched/compact-total-javis-on.jpg) |
| Off | [Home with exact total](assets/windows-matched/compact-total-rust-off.jpg) | [Home with exact total](assets/windows-matched/compact-total-javis-off.jpg) |

[Windows Appearance with the saved compact total](assets/windows-matched/compact-total-rust-appearance.jpg)

## Windows glass styles

I compared Acrylic, Accent Blur, Mica, and Mica Alt with Javis v0.109.0 on Windows 11. Both apps used the same 290 generated Today tokens. The captures use Light theme, a 760 × 760 window, and 100% scaling.

I saved Mica Alt in Rust Appearance and restarted the same profile. Home reported Mica Alt after reopening. Dashboard followed the main window when set to **Inherit from app** and used Solid when set to **Solid**. The fallback to Acrylic when Mica is unavailable is covered by a test.

| Selection | Rust main window | Windows DWM type | Dashboard inherits | Dashboard set to Solid |
| --- | --- | ---: | --- | --- |
| Acrylic | Acrylic | 3 | Acrylic | Solid |
| Accent Blur | Accent Blur | 1 | Accent Blur | Solid |
| Mica | Mica | 2 | Mica | Solid |
| Mica Alt | Mica Alt | 4 | Mica Alt | Solid |

| View | Rust | Javis |
| --- | --- | --- |
| Appearance | ![Rust Appearance with Mica Alt saved](assets/windows-matched/glass-style-rust-settings.jpg) | [Javis Appearance with Mica Alt selected](assets/windows-matched/glass-style-javis-settings.jpg) |
| Home | [Rust Home after restarting with Mica Alt](assets/windows-matched/glass-style-rust-home.jpg) | [Javis Home with Mica Alt](assets/windows-matched/glass-style-javis-home.jpg) |

## Windows Glass Backdrop setting

I used the same 290 generated Today tokens in Rust and Javis v0.109.0. Both captures used Light theme, a 760 × 760 window at 100% scaling, and a generated background behind the app.

I switched Rust from Accent Blur to **Transparent** and restarted the same profile. The window kept its 35% tint without the native backdrop. Switching back to **System** restored Accent Blur. Javis kept Accent Blur as its saved style when switching between both modes.

Dashboard followed the transparent main window with **Inherit from app** and stayed opaque when set to **Solid**. Tests cover the opaque fallback when Windows disables transparency.

| Mode | Rust | Javis |
| --- | --- | --- |
| Transparent | ![Rust Appearance after restarting with Transparent](assets/windows-matched/glass-backdrop-rust-transparent.jpg) | [Javis Appearance with Transparent](assets/windows-matched/glass-backdrop-javis-transparent.jpg) |
| System | [Rust Appearance with Accent Blur restored](assets/windows-matched/glass-backdrop-rust-system.jpg) | [Javis Appearance with Accent Blur restored](assets/windows-matched/glass-backdrop-javis-system.jpg) |

Rust uses a stronger tint in System mode. The Glass and Depth controls are still tracked under Windows Appearance.

## Windows Glass tint

I used the same 290 generated Today tokens in Rust and Javis v0.109.0. Both captures used Transparent, Light theme, a 760 × 760 window at 100% scaling, and the same generated background.

At the default **35%**, the generated background remained visible through the window tint. At **100%**, the panel was opaque. I saved 100% in Rust Appearance and reopened the same profile. The slider and the opaque panel carried over.

I also checked **System** with Acrylic and a 70% tint. The same value appeared in the main window and the separate Dashboard. The explicit Dashboard Solid choice stayed opaque. Tests cover Windows accessibility fallback and the saved range.

| Tint | Rust | Javis |
| --- | --- | --- |
| 35% | ![Rust Glass tint at 35 percent](assets/windows-matched/glass-tint-rust-default.jpg) | [Javis Glass tint at 35 percent](assets/windows-matched/glass-tint-javis-default.jpg) |
| 100% | [Rust Glass tint at 100 percent after reopening](assets/windows-matched/glass-tint-rust-full.jpg) | [Javis Glass tint at 100 percent](assets/windows-matched/glass-tint-javis-full.jpg) |

## Windows Depth

I compared Depth **0** and **100** in Rust and Javis v0.109.0. Both apps used the same 290 generated Today tokens, a 760 × 760 Light window at 100% scaling, the generated background, and a **70% Glass tint**.

Depth 100 makes dividers and the main-window control outlines stronger. I saved 100 in Rust and reopened the same profile. The setting carried over, and Glass stayed at 70%. A workspace style test checks Dashboard dividers take the same Depth and verifies that text, selection outlines, and Glass are independent.

| Depth | Rust | Javis |
| --- | --- | --- |
| 0 | [Rust Appearance at Depth 0](assets/windows-matched/glass-depth-rust-default.jpg) | [Javis Appearance at Depth 0](assets/windows-matched/glass-depth-javis-default.jpg) |
| 100 | ![Rust Appearance at Depth 100 after reopening](assets/windows-matched/glass-depth-rust-full.jpg) | [Javis Appearance at Depth 100](assets/windows-matched/glass-depth-javis-full.jpg) |

## Windows background image

Both apps showed **290 Today tokens** in a 760 × 760 floating window at 100% scaling. I used the same generated PNG and synthetic backdrop with Light appearance, Transparent glass at 70%, and image opacity at 28%.

I preloaded the PNG in each isolated profile and reopened both apps. The saved image appeared in both windows. I moved each test profile copy aside and reopened the apps again to capture the no-image state.

| Appearance | Rust | Javis v0.109.0 |
| --- | --- | --- |
| Saved image after reopen | ![Rust Appearance with the saved test image](assets/windows-matched/background-image-rust-active.jpg) | [Javis Appearance with the saved test image](assets/windows-matched/background-image-javis-active.jpg) |
| Reopened without the image | [Rust Appearance without the test image](assets/windows-matched/background-image-rust-baseline.jpg) | [Javis Appearance without the test image](assets/windows-matched/background-image-javis-baseline.jpg) |

The Rust Appearance panel covers the image behind its controls. More of the image shows through the Javis panel. The library tests cover importing a local image, failed replacement, JPEG rotation, and file removal. [Native Windows background image checks](#native-windows-background-image-checks) cover the later pass.

### Native Windows background image checks

I chose the same generated PNG through each Windows file picker. Both apps showed the image at 28% after reopening. I moved each temporary profile copy aside while the window was open, then used the app's remove control. Both apps cleared the image and reopened without it. The original PNG was unchanged. A Rust library test covers deleting the profile copy.

For the fallback check, both apps started with the same saved PNG, 290 Today tokens, 28% image opacity, and 70% Transparent glass. Both windows were 760 × 760 at 100% scaling in Light. With the Windows transparency preference temporarily set to disabled in the registry, Rust showed an opaque surface and kept the image selection and opacity in Appearance. The running Javis v0.109.0 capture was unchanged during the registry check. I restored the previous Windows setting after each capture.

| State | Rust | Javis v0.109.0 |
| --- | --- | --- |
| Reopened after choosing the image | ![Rust Appearance with an image selected through the picker](assets/windows-matched/background-picker-rust-reopened.jpg) | [Javis Appearance after choosing the image](assets/windows-matched/background-picker-javis-reopened.jpg) |
| After using the remove control | [Rust Appearance without an image](assets/windows-matched/background-picker-rust-cleared.jpg) | [Javis Appearance without an image](assets/windows-matched/background-picker-javis-cleared.jpg) |
| Transparency disabled during the separate preference check | [Rust opaque fallback](assets/windows-matched/background-picker-rust-opaque.jpg) | [Javis during the same preference check](assets/windows-matched/background-picker-javis-reopened.jpg) |

## Windows Settings panel tint

I compared Rust and Javis v0.109.0 in 760 × 760 windows at 100% scaling. Both used the same 290 Today tokens, synthetic background image, 28% image opacity, and 70% Transparent glass.

The background now shows through the collapsed rows and the expanded Appearance section. Rust uses the panel color behind each section, at 35% when collapsed and 55% when expanded. Tab focused Appearance and Space opened it while focus stayed on the heading.

| Theme | Rust | Javis |
| --- | --- | --- |
| Light | ![Rust Appearance with a light Settings tint](assets/windows-matched/settings-panel-tint-rust-light.jpg) | [Javis Appearance in Light](assets/windows-matched/settings-panel-tint-javis-light.jpg) |
| Dark | [Rust Appearance in Dark](assets/windows-matched/settings-panel-tint-rust-dark.jpg) | [Javis Appearance in Dark](assets/windows-matched/settings-panel-tint-javis-dark.jpg) |

The backdrop test covers the effective solid surface, where Rust keeps the opaque Settings fill. The native captures used Transparent glass in both apps.

## Windows Main currency

I opened Settings → Main in Rust and Javis v0.109.0 with the same priced fixture, 400 Today tokens, and a manual EUR rate of 0.80. Both editors are below the usage-range controls.

I changed the fixture rate to 0.90 EUR per USD, returned to Home, and reopened both profiles. Home showed 400 tokens and €2.70 from the same generated $3.00 USD cost. Main showed EUR with the saved rate after reopening.

| Reopened with the saved manual rate | Window capture |
| --- | --- |
| Rust | ![Rust Main with a saved EUR rate of 0.90](assets/windows-matched/main-currency-rust.jpg) |
| Javis v0.109.0 | [Javis Main with a saved EUR rate of 0.90](assets/windows-matched/main-currency-javis.jpg) |

## Windows view switcher

I compared Settings → Main in Rust and Javis v0.109.0 in 760 × 760 windows at 100% scaling. Both used the same synthetic backdrop and showed 290 Today tokens.

I moved Tools ahead of Home with Arrow Up on the Rust reorder grip and by dragging in Javis. After hiding Home and leaving Settings, both apps showed Tools. Both reopened on Tools with Home hidden. Showing Home again restored its position after Tools.

| Reopened with Home hidden | Window capture |
| --- | --- |
| Rust | ![Rust Main settings with Tools first and Home hidden](assets/windows-matched/main-view-switcher-rust.jpg) |
| Javis v0.109.0 | [Javis Main settings with Tools first and Home hidden](assets/windows-matched/main-view-switcher-javis.jpg) |

Rust profiles without view preferences start with the existing 13 switcher entries shown. Javis defaults to hiding Status. Rust tests cover the last-view guard, a failed save, stable keyboard focus across two moves, and the positions of hidden views.


## Windows General and Window shortcuts

I compared Rust and Javis v0.109.0 in 760 × 760 windows at 100% scaling with Light appearance and the same 290 Today tokens. Both place language, sign-in, and Discord Rich Presence in General and the global shortcut in Window. Rust General shows the build version and project links. The Rust fixture disables sign-in changes during the replay.

Both profiles reopened in Portuguese (Brazil). I restored English afterward. In Rust, leaving Window canceled recording and kept the saved **Ctrl+Alt+Shift+F9**. The same shortcut hid the focused window and brought it back from the fixture window. Javis displayed the same saved chord. The earlier Windows shortcut comparison records the Javis hide and reveal check. [Earlier shortcut results](WINDOWS_SHORTCUTS.md#compare-with-javis)

| Settings | Rust | Javis v0.109.0 |
| --- | --- | --- |
| General | ![Rust General with language, integrations and build version](assets/windows-matched/general-rust.jpg) | [Javis General](assets/windows-matched/general-javis.jpg) |
| Window shortcut | [Rust Window showing the saved shortcut](assets/windows-matched/window-shortcut-rust.jpg) | [Javis Window showing the same shortcut](assets/windows-matched/window-shortcut-javis.jpg) |

Javis app updates, advanced configuration, and support diagnostics remain under the General maintenance comparison. The real Discord client check is tracked in [issue #194](https://github.com/The-Minion-oOo/token-monitor-rust/issues/194).


## Windows surface settings tabs

I compared Rust and Javis v0.109.0 in Light at 760 × 760 and 100% scaling, with the same 290 Today tokens. Both opened Window on Main Window, with separate Edge Dock, Floating bubble, and Tray tabs. Window mode and the shortcut are on Main Window. Rust's **Hide taskbar icon** stays on Tray.

Right Arrow switched through Edge Dock and Floating bubble, End opened Tray, and Home returned to Main Window in both apps. In Rust, leaving Main Window canceled shortcut recording. Normal saved and Floating restored from the same tab. The benchmark command for the native **Tray Display → Custom** action opened Tray directly. The routing tests cover the Edge Dock and Main Window destinations. The layout test also checks the two-row tab arrangement at 340 points.

| Setting | Rust | Javis v0.109.0 |
| --- | --- | --- |
| Initial Main Window tab | ![Rust Main Window with the four surface tabs](assets/windows-matched/window-main-tab-rust.jpg) | [Javis Main Window](assets/windows-matched/window-main-tab-javis.jpg) |
| Tray tab | [Rust Tray](assets/windows-matched/window-tray-tab-rust.jpg) | [Javis Tray](assets/windows-matched/window-tray-tab-javis.jpg) |

Taskbar placement, hover, and native tray delivery remain under the Windows tray checks. [Parity checklist](PARITY_CHECKLIST.md#windows-visual-parity-open)

### Remaining Window controls

I compared every control in the four tabs with the Javis v0.108.0 source. Changes now save as I make them, so the Save buttons are gone. A dot on each optional tab shows whether that surface is on. The captures above are from before this change.

![Window settings with the Main Window and Edge Dock tabs.](assets/windows-window-settings.png)

| Tab | Matches Javis | Still different in Rust |
| --- | --- | --- |
| Main Window | Floating, Normal, and Desktop Pinned, shortcut recording and Clear | Starts in Normal. **Keep above taskbar** also covers the bubble. Windows-key shortcuts and F12 aren't accepted |
| Edge Dock | Three visibility modes, trigger area, screen edge, **Show on all displays**, rail and detail sizes, low-limit colours, the arc while a tool works and the circle while it waits | No glass style. Low-limit colours apply to the Quota value |
| Floating bubble | Click or hover, icon, tokens, cost, limits, live rate, or a custom layout, hidden in tray-only and Desktop Pinned | A partial cost shows as **--** |
| Tray | Show or hide the icon, the display choices, a custom icon, tray-only mode, Hide taskbar icon | No Token Monitor badge on provider icons. The rows of the tooltip and menu have their own choices |

Rust also keeps its display picker, **Hide during fullscreen**, **Reset position**, and local Codex quota rows. Existing settings files load with their previous choices.

### Custom layouts

The Edge Dock, the floating bubble, and the tray icon can each show items I choose. I drag an item or move it with the arrow keys, and click it for its options. [Edge Dock](WINDOWS_EDGE_DOCK.md) · [Floating bubble](WINDOWS_FLOATING_BUBBLE.md) · [Tray icon](WINDOWS_TRAY_READOUTS.md#custom-icon)

I used the same generated usage and the same six items in both apps, in Dark at 460 × 1000 and 100% scaling. Javis ran v0.109.0, and I gave its window the same generated limits.

| Javis v0.109.0 | Rust |
| --- | --- |
| ![Javis tray settings with a custom icon](assets/windows-matched/window-tray-custom-javis.jpg) | ![Rust tray settings with a custom icon](assets/windows-matched/window-tray-custom-rust.jpg) |

These parts are still different:

- **Token Monitor icon** is the Σ of each app. Mine is a folded one in white and blue on a dark tile, and Javis draws a plain one in a frame.
- MiniMax and Xiaomi MiMo show a letter in a small tray icon, where their logos can’t be read. Zed, Factory Droid, TypeSafe, Hark, and OpenDesign have their logos now.
- Kimi’s white K turns black on a light taskbar. The bubble’s logos have no glow around them.
- Antigravity is one blue in the tray and the bubble, where Javis draws it in several colors.
- The icon has no room to mark a partial cost, so Rust shows **--** there. Javis shows the priced amount.
- Rust leaves a little more space between the items.
- Rust keeps the rows of the tooltip and the menu under **Tooltip and menu**, and notes that one to three items work best in the tray.

The tests cover defaults, reopening, older files, and which rows appear or are disabled. Native captures and pointer checks are still open.

### Edge Dock on two displays

I turned on **Show on all displays** in both apps, with two displays of 2560 × 1440 at 100% scaling and the same generated usage in Dark. Javis ran v0.114.0. Both docks have the same size and sit at the same height on both displays, and the rows show the same values.

![The Edge Dock on two displays, Rust on the left and Javis v0.114.0 on the right](assets/windows-matched/edge-dock-displays.jpg)

The Sessions row shows the logos of the working tools, and a thin arc turns inside the ring while a tool works. Rust moves the arc ten times a second and Javis thirty times. In a release build it took less than half a percent of one core, measured over 40 seconds with one dock. A new dock starts with the connected limits in both apps.

The cards show the same parts as in Javis v0.114.0: session rows with their state, model, age and context, tools and models with shares, the live rate with its curve, today's sessions in the cache card, and the plan and age of a limit. I compared them with its source and drew mine off screen. A side-by-side capture is still open. [What still differs](WINDOWS_EDGE_DOCK.md#compare-with-javis)

## Windows Main model ranking

I chose **Cost** under **Settings → Main → Models** in Rust. Models put Daily Codex first, and Home kept Daily Claude first. Rust reopened with Cost saved. **Reset ranking** returned Today's Models to token order. The native Rust captures were 760 × 760 in Light.

I replayed the same generated logs through the isolated Javis v0.109.0 renderer. It kept the Cost preference after reopening and returned to token order after saving Tokens. Both apps kept the Cost choice while using token order for Yesterday's unpriced data.

| Generated usage | Models with Cost selected | Home |
| --- | --- | --- |
| Today, 400 tokens and $0.59 | Daily Codex first at 140 tokens and $0.42, then Daily Claude at 260 tokens and $0.17 | Daily Claude first |
| Yesterday, 500 unpriced tokens | Archive Claude first at 320, then Archive Codex at 180 | Token order |

![Rust Main with Cost selected in the Models settings](assets/windows-matched/ranking-main-rust.jpg)

[Rust Models ranked by cost](assets/windows-matched/ranking-models-rust.jpg) · [Rust unpriced Models in token order](assets/windows-matched/ranking-unpriced-rust.jpg)

The native Javis v0.114.0 window shows **Cost** selected under **Settings → Main → Models** with the same 400 generated Today tokens. The capture used Light, 100% app zoom, and a 760 × 760 window. [Issue #452](https://github.com/The-Minion-oOo/token-monitor-rust/issues/452)

![Javis v0.114.0 Main with Cost selected in the Models settings](assets/windows-matched/javis114-models-inspector-cost.jpg)

## Windows Main middle date tab

I chose **Yesterday** in **Settings → Main → Default middle date tab** while Today was active. Today stayed selected. I opened Yesterday from the widget, returned to Settings, and chose **Last 7 Days**. Home returned to the active 7D tab with 290 generated tokens. The startup usage range stayed Today.

The isolated Javis v0.109.0 renderer kept Today active and switched the active middle range in the same cases. Both Dashboards showed Today, Last 7 Days, and All Time in follow mode, with 290 tokens for Last 7 Days. Turning follow mode off restored Today and Yesterday. Both profiles kept those choices after restarting.

![Rust Main with Today as the startup range and Last 7 Days as the middle tab](assets/windows-matched/main-middle-rust.jpg)

The Rust layout tests cover hiding a selected range and resetting the custom order. The Rust capture uses Light at 760 × 760 and 100% scaling. [Rust Home after returning from Settings](assets/windows-matched/main-middle-home-rust.jpg) · [PR #455](https://github.com/The-Minion-oOo/token-monitor-rust/pull/455)

## Windows Home active days

I generated usage on three dates, including one outside the Home calendar. Rust showed **3 active days** with All Time and **2 active days in the last 12 months** after I saved that range in Main. The calendar covered the same months and Today stayed at 290 tokens. The isolated Javis v0.109.0 renderer showed both counts with the same inputs. Both kept Last 12 Months after reopening.

All Time is the default. Rust counts a date once when it appears in both the current logs and the retained archive. A failed lifetime check or an unreadable older retained day leaves the rolling count available when the rolling data is complete.

| All Time | Last 12 Months |
| --- | --- |
| ![Home shows 3 active days](assets/windows-matched/home-active-days-all-rust.jpg) | ![Home shows 2 active days in the last 12 months](assets/windows-matched/home-active-days-year-rust.jpg) |

The Rust window captures use Light at 760 × 760 and 100% scaling. [Main setting](assets/windows-matched/home-active-days-setting-rust.jpg) · [PR #457](https://github.com/The-Minion-oOo/token-monitor-rust/pull/457)

## Windows Home heatmap color

I compared the native Rust window and the isolated Javis v0.109.0 renderer with the same three generated days and custom prices. Cost is the default. The $0.63 day used the strongest cost shade, the $0.0665 day used a lighter shade, and the unpriced day stayed unshaded. Tokens colored all three recorded days from their totals. The chart and active-day count kept the same dates.

| Generated usage | Verified cost | Cost shade | Token shade |
| --- | ---: | ---: | ---: |
| Today · 290 tokens | $0.0665 | 1 | 4 |
| 12 days earlier · 240 tokens | $0.63 | 4 | 4 |
| 4 days earlier · 210 tokens | Unpriced | 0 | 3 |

The Cost shade uses known prices from the existing lifetime graph when its model totals match and the day's tool totals still agree. Both profiles reopened with Tokens selected. The separate Dashboard inherited Tokens and switched to Cost when I changed its own control.

| Cost | Tokens after reopening |
| --- | --- |
| ![Rust Home calendar shaded by verified costs](assets/windows-matched/home-heatmap-cost-rust.jpg) | ![Rust Home calendar shaded by token totals](assets/windows-matched/home-heatmap-tokens-rust.jpg) |

[Main setting](assets/windows-matched/home-heatmap-settings-rust.jpg) · [PR #459](https://github.com/The-Minion-oOo/token-monitor-rust/pull/459)

## Windows Home row counts

I used 56 generated sessions and 56 models for the Today view. Both builds started with five of each. I saved two Models rows and three Sessions rows and verified those counts after reopening. The Today total stayed at 7,196 tokens.

The Javis v0.109.0 renderer also showed 50 rows in each section at the upper limit and returned to five after reset. Rust tests cover the model ranking at 50, the session preview's retained rows, and keeping running or waiting sessions visible outside the chosen count. Changing the count uses the existing usage snapshots.

![Rust Home after reopening with two models and three sessions](assets/windows-matched/home-rows-reduced-rust.jpg)

[Main setting](assets/windows-matched/home-rows-settings-rust.jpg) · [PR #461](https://github.com/The-Minion-oOo/token-monitor-rust/pull/461)

## Windows Home limits display

Under **Settings → Main**, choose **Default**, **Text**, or **Progress bars**, then select **Save layout**. Default keeps compact meters beside the readings. Text shows the percentages and reset times alone. Progress bars puts a wider meter below each reading. Older Main layouts keep Default.

I used generated five-hour and weekly Codex windows with **65%** and **80%** remaining. Rust's native window and the isolated Javis v0.109.0 renderer used the same readings at 360 × 650 and 100% scaling. Both showed the two reset times and kept Progress bars after reopening. I checked the Default and Text layouts before saving Progress bars in Rust.

| Default | Text | Progress bars after reopening |
| --- | --- | --- |
| ![Rust Home with compact limit meters](assets/windows-matched/limit-display-default-rust.jpg) | ![Rust Home with percentages and no limit meters](assets/windows-matched/limit-display-text-rust.jpg) | ![Rust Home with a wide meter below each limit reading](assets/windows-matched/limit-display-bars-rust.jpg) |

[Main display setting](assets/windows-matched/limit-display-setting-rust.jpg) · [Issue #462](https://github.com/The-Minion-oOo/token-monitor-rust/issues/462)

## Windows General release checks

Open **Settings → General → About** to see the installed version. Choose **Stable** for full releases or **Preview** to include prereleases. Preview builds start on Preview, and stable builds start on Stable. The choice is saved when you change it. **Check for updates** reads the public release list. The result can show an available release, the latest published version, an empty channel, or a retry message. **View release notes** opens the matching release page.

| Generated release feed | Rust | Javis v0.109.0 metadata check |
| --- | --- | --- |
| Installed and published are both 0.1.0-preview.5 | Up to date | Current |
| Installed 0.1.0-preview.5, published 0.1.0 | Update available, with a release notes preview | Newer release, with a link to view the release |
| Feed connection fails | Could not reach GitHub | Update check error |

I exercised the Rust window with a local release feed at 760 × 760 in Light. I changed to Stable, retried after the connection failure, and confirmed Stable after reopening. The Javis comparison uses its pinned release metadata and Settings presentation code with the same generated versions. Rust checks also cover page ordering, prerelease filtering, rate limiting, and an empty channel.

| Update available | Offline |
| --- | --- |
| ![Windows General shows a newer release and generated notes](assets/windows-matched/update-check-available-rust.jpg) | ![Windows General shows a connection error and a check button](assets/windows-matched/update-check-offline-rust.jpg) |

[Issue #464](https://github.com/The-Minion-oOo/token-monitor-rust/issues/464)

## Windows General advanced settings

Open **Settings → General → Advanced** to see the version reported by the active Tokscale scanner. **Check again** reads the version again. **Tokscale project** opens the upstream project page. **Open profile folder** opens the active app configuration directory in File Explorer. **Network proxy** sets the proxy for AI tool limits, Provider status and Hub sync. [Proxy routing](WINDOWS_CODEX_PROXY.md)

I compared Rust with Javis v0.109.0 on the same generated usage at 760 × 760, 100% scaling, and Light. Both reported Tokscale **4.25.0**. Javis **Open Config** opens its user data directory. In Rust, File Explorer opened the generated profile selected on launch. The proxy controls moved here from AI Tool Limits after these captures. When the generated scanner was unavailable, **Check again** showed the version as unavailable.

| Scanner available | Scanner unavailable |
| --- | --- |
| ![Windows Advanced shows Tokscale 4.25.0 and profile controls](assets/windows-matched/advanced-general-rust.jpg) | ![Windows Advanced shows that the installed version is unavailable](assets/windows-matched/advanced-unavailable-rust.jpg) |

[Issue #466](https://github.com/The-Minion-oOo/token-monitor-rust/issues/466)

## Windows General support diagnostics

Open **Settings → General → About → Diagnostics**, then choose **Generate report**. The report opens in a preview under the buttons. **Copy report** puts the same text on the clipboard, and **Regenerate** reads everything again. The app does not send or save the report.

![Diagnostics in General settings.](assets/windows-support-diagnostics.png)

I compared the panel with the Javis v0.108.0 source. The link placement, wording, button states, and preview match. Rust has its own report fields:

| Section | What it lists |
| --- | --- |
| Environment | App, Tokscale and Windows versions, architecture, language, and uptime |
| Configuration | Deleted usage, CatPaw and WSL switches, and whether a proxy is set |
| Hub Runtime and Hub Devices | Hub mode, network type, transport, connection state, and device counts |
| Collector, Clients and Limits | Collection mode, last success, failure codes, sources found, and whether each tool has usage |
| Findings and Resources | Detected problems, then CPU and memory use |

The report accepts only fixed words, switches, numbers, times, and version numbers. Error messages become fixed codes. Names, paths, addresses, secrets, accounts, projects, sessions, and token totals have no field. Javis also prints token totals per tool, the time zone name, its iCloud folder, and version text from other devices. I left those out of Rust.

One test fills the app state with private-looking values and checks that none reach the report. To repeat the check in the app with a generated profile, run:

```powershell
python benchmarks/windows_support_report.py --exe target/debug/token-monitor-rust.exe --scanner path/to/tokscale.exe
```

## Windows Appearance presets and colors

I compared the Appearance code in Javis v0.108.0 with Rust. Rust now uses the same four theme choices, preset values, vendor colors, and theme code format. Its wording for these controls comes from Javis in all seven display languages.

![Appearance settings with presets and vendor colors.](assets/windows-appearance-settings.png)

| Preset | Accent | Chart | Background | Text | Muted text |
| --- | --- | --- | --- | --- | --- |
| Light | `#1F1E1C` | `#73BDF5` | `#FFFFFF` | `#1F1E1C` | `#54524E` |
| Dark | `#ECEBE8` | `#73BDF5` | `#121212` | `#ECEBE8` | `#A3A19F` |
| Classic | `#B7EAD4` | `#73BDF5` | `#303438` | `#EEF5FB` | `#A3ADBB` |

Follow system uses Light or Dark with its own saved changes. If Windows reports no theme, Rust uses the manual palette, which starts as Classic. A saved color must be `#` and six HEX digits. Rust ignores invalid colors and unknown names. A manual palette that matches a preset selects that preset.

`TM1` theme codes leave out the default chart color. `TM2` codes include a custom one. Both apps accept the same codes. Vendor colors stay in the profile. The list matches Javis except for Moonshot, which I left out.

The order and visibility of tool rows moved from here to **Settings → Collection**, and a saved choice is copied once. Interface and display fonts, Motion, and the Advanced display options came after these captures. Plugin skins are left out. Zoom changes when the slider is released, because resizing the window during the drag would move the slider away from the pointer.

Tests cover the preset values, invalid colors, separate Light and Dark changes, reset, reopening, the missing system theme, theme codes, typed percentages, held arrow keys, a theme switch during a drag, and a failed settings read or save. A layout test draws the section at 320 logical pixels in every language, text size, and both themes. Native pointer and keyboard checks remain open. A matched Dark capture is under [Windows Settings look](#windows-settings-look). The benchmark build opens this section with `settings-appearance`. `settings-appearance-colors` also opens both color groups, and `settings-appearance-vendors` scrolls to **Vendor Colors**.

## Windows Collection settings

Open **Settings → Collection → Sources and export**. I matched the controls with the Javis v0.108.0 source:

![Collection and AI Tool Limits settings.](assets/windows-collection-settings.png)

| Javis control | Rust |
| --- | --- |
| Collection frequency | Same choices, default, and wording |
| Trend scan interval | Same choices, 15 minutes by default |
| Full scan | **Start scan**, a disabled **Scanning…** state, and the same result messages |
| Scan tools inside WSL | Same switch and note, off by default |
| Preserve deleted session usage | Same switch and paused state, on by default. Both keep the models, projects and costs of deleted sessions |
| Clear retained data | Asks inside the section instead of a separate dialog |
| Auto-export to a folder | Same status label, folder button, and six frequencies. The details stay hidden while it is off |
| Manual export… | Writes both files to the chosen folder and shows the result on the button |

Every control now saves when it changes. Tests reopen the settings and check that an edit to one control leaves the other saved values alone, including files written before the trend interval existed.

Collection starts with the list of tools. **Track** decides whether a tool is collected. The eye shows or hides its row in **Tools**, and the pin moves it to the top. Drag a row by its mark, or focus it and use the arrow keys, Home and End. The search field finds a tool by name. The last tracked tool can't be turned off. Turning a tool off keeps its retained history, and hiding a row leaves the total as it was. Both apps track every tool except CatPaw until you change it.

I captured both apps at 480 × 900 with the same generated usage. Cursor, Antigravity, and Qwen were off in both, and I added empty Gemini CLI, Qwen, and Grok Build folders to show the other states.

| Javis v0.109.0 | Rust |
| --- | --- |
| ![Javis tool list in Collection](assets/windows-matched/collection-tools-javis.jpg) | ![Rust tool list in Collection](assets/windows-matched/collection-tools-rust.jpg) |

Rust keeps its extra source folders and a range for each export. These parts of the Javis section are still different:

- A tracked tool shows a green dot once it has usage. Without usage it says **Waiting for data** when a source folder exists and **Not installed** when none does. A tool that isn't tracked says **Has data**, **Detected**, or nothing. Rust checks the folders when this section opens and after each scan. Cursor and Antigravity always wait for data, because Rust reads copies of their usage and can't tell whether they are signed in or open. Javis asks for the sign-in or the open app there. It can also open a tool to show its sources and last output.
- A tool with records that can’t be read says **Needs review**. Rust leaves those records out. Javis counts a number that it can’t read as 0.
- In these captures the header names what the section holds. It now counts healthy tools and tools to review, as in Javis.
- Rust starts with its own tool order. Javis puts Qoder and Qoder CN in one row, so it counts one tool less.
- **Collect trend data** has no switch in Rust, and I left it out on purpose. Javis reads This Month on its own, so only Trends and the longer ranges go away there. Rust adds This Month up from the saved days, and keeps those days when a tool deletes its logs. Without them, This Month, the other ranges, the exports and Hub sync would be empty.
- **WSL detection** has the same states and tools as Javis, and also names stopped distributions. Rust leaves out the note about SQLite tools, because it reads their databases. [WSL usage](WINDOWS_WSL_USAGE.md#detected-distributions-and-tools)
- An export writes the same four files. Rust can also export one range, leaves out sessions, and keeps an unknown cost empty instead of 0. [Export format](WINDOWS_MANUAL_EXPORTS.md)

I ran a full scan, deleted the generated Codex log, scanned again, and cleared the archive in the built app. The Codex session stayed until the clear and was gone after the next scan. Claude Code usage came back from its log, and the settings file did not change. To repeat it:

```powershell
python benchmarks/windows_collection_controls.py --exe target/debug/token-monitor-rust.exe --scanner path/to/tokscale.exe
```

### Codex Work

The three Codex Work switches have the same names, order, and defaults as in Javis v0.114.0. I captured both at 460 × 1000 in Dark with the same generated usage. Both collecting switches were off, so neither app contacted OpenAI.

![Rust and Javis v0.114.0 side by side: the Codex Work switches in the Collection settings.](assets/windows-matched/codex-work-settings.jpg)

Javis has the switches inside the opened Codex row and explains them in a hint under the pointer. Rust has no page for a single tool, so they have a card of their own. It says before you turn a switch on what the app connects to, what it reads, and what it doesn't send. [Tasks from ChatGPT](WINDOWS_COLLECTION.md#tasks-from-chatgpt)

### Cursor usage

I show only the Rust card, because the two apps sign in to Cursor in different ways. On the right is the sync with its switch turned on and no saved token, so the app contacted nobody. [Cursor usage](WINDOWS_CURSOR_EXPORTS.md)

![The Cursor usage card in Rust with account exports, and with the sync turned on.](assets/windows-matched/cursor-usage.jpg)

For a capture with a generated profile, start the app with `--benchmark` and send `settings-collection` on standard input.

## Windows AI Tool Limits settings

Open **Settings → AI Tool Limits**. I matched the controls with the Javis v0.108.0 source:

| Javis control | Rust |
| --- | --- |
| Provider switches | Every provider, grouped as **Enabled** and **Disabled** with counts, with search and drag to reorder |
| Refresh | Adaptive, 1, 2, 5, 15, or 30 minutes, with 5 minutes by default |
| Adaptive | Same pace: every 5 minutes, and as often as every minute when a quota is running out |
| Show Source | Adds **RPC** or **Local** after the update time. Off by default |
| Mask account emails | Shows `f***t@example.com` when a Codex profile is checked, and for emails in Hub account labels, Codex profile names, plan names, and subscription or top-up accounts. Two accounts whose masked addresses look the same get a short mark, such as `#3fa91c`. Text fields still show the full email. Off by default |
| Bars show | **Remaining** by default, or **Used** |

A disabled tool is not read, and it is not on the Limits page. Turning off Codex also stops the quota reading for Home, Dashboard, Tray, and Edge Dock. **Used** changes the bars and percentages in those places, and on the Limits page. Low-limit colors and quota alerts still follow what remains.

Tests check the defaults, reopen the settings after each edit, and confirm that only that value changed.

These parts are still different:

- Javis can sign in to some providers through a browser window. Rust takes a pasted credential or the sign-in of an installed tool.
- Javis has options of its own for some providers. Rust has the forecast for Codex resets, the estimate for OpenCode Go and the total for WorkBuddy. It doesn’t have the prepaid balance of Claude, which needs a sign-in to claude.ai, or the choice of a source for Antigravity. Rust reads that from the `agy` command only.
- Account panels for each provider need live sign-ins, so I left them out of this comparison.

For a capture with a generated profile, start the app with `--benchmark` and send `settings-limits` on standard input.

## Windows Limits view

**Limits** shows every provider that is turned on, with its accounts, plan, windows, and reset times. A click on a provider in **AI Tool Limits** opens its key and account settings. [Codex limits](WINDOWS_CODEX_LIMITS.md) · [Tool quotas](WINDOWS_TOOL_QUOTAS.md) · [Quota history](WINDOWS_QUOTA_HISTORY.md)

I used the same generated usage and limits in both apps, in Dark at 460 × 1000 and 100% scaling. Javis ran v0.109.0. Both show the same percentages for Claude and Codex, and two providers without a key.

| Javis v0.109.0 | Rust |
| --- | --- |
| ![Javis Limits with two providers read](assets/windows-matched/main-limits-javis.jpg) | ![Rust Limits with two providers read](assets/windows-matched/main-limits-rust.jpg) |

These parts are still different:

- In these captures Zed, Factory Droid, TypeSafe, Hark, OpenDesign, and Xiaomi MiMo show a letter. They have their logos now.
- Rust leaves out the Claude plan here, because the readings from the Claude Code status line don't name it.

Home shows the same limits and draws them again only when a countdown changes. No provider was contacted for these captures.

### Usage of every device

As in Javis v0.114.0, the totals in the main window, the tray and the bubble count every device on a Hub. [How it works](WINDOWS_HUB_DEVICES.md#usage-of-every-device)

These parts are different:

- The header names the number of devices, and a line says how old the numbers are while the Hub is away. Javis says only that it is offline.
- **Discord Rich Presence** counts this computer. Javis counts every device there. Rust has a switch for it, **Count all devices**, which is off at first, because the number is public.
- An export lets you choose between all devices and this computer. Javis always writes all of them. A schedule from an earlier version of Rust stays on this computer.
- An export waits for a device whose usage is missing. Javis waits only when the whole history is missing.

### Limits of other devices

I connected both apps to the same test Hub with two made-up devices and turned on **Show Source**. One device had just reported a Claude and a second Codex account. The other had last reported a Cursor account three hours ago.

![Rust and Javis v0.114.0 side by side: the Limits page with accounts of two other devices, one of them out of date.](assets/windows-matched/limits-other-devices.jpg)

Both apps count the two Codex accounts together, name the device behind each reading, and mute the old one. These parts are still different:

- Javis can switch between Codex accounts there. Rust only marks the one that is signed in on this PC, with the same check.
- Rust draws the Cursor bar in light gray. Javis draws it in Cursor's black, which hardly shows on the dark background.
- Beside Account 1, Rust names the interface it read the account from, and Javis names the program.
- Rust shows the computer name of a device. Javis shows its device ID.

[How the limits of every device work](WINDOWS_HUB_DEVICES.md#limits-of-every-device)

## Windows Dashboard Subscriptions

Subscriptions shows the monthly spend, its history, the billing calendar, and a card for every service. Records are edited in the drawer. [How Subscriptions works](WINDOWS_SUBSCRIPTIONS.md)

I used the same generated plans, top-ups, and usage in both apps, in Dark at 100% scaling and 1180 pixels wide. Javis ran v0.109.0. Both show $216 a month, $1,463 paid this year, $200 charged in December, and eight records in six active services and one ended one.

| View | Javis v0.109.0 | Rust |
| --- | --- | --- |
| Subscriptions | ![Javis Dashboard Subscriptions](assets/windows-matched/dashboard-subscriptions-javis.jpg) | ![Rust Dashboard Subscriptions](assets/windows-matched/dashboard-subscriptions-rust.jpg) |
| Editing a plan | ![Javis subscription form in the drawer](assets/windows-matched/dashboard-subscription-form-javis.jpg) | ![Rust subscription form in the drawer](assets/windows-matched/dashboard-subscription-form-rust.jpg) |

These parts are still different:

- In these captures a few services, such as Factory Droid and Zed, show their first letter. They have their logos now.
- Rust adds **(partial)** and **≥** when some usage has no price, and writes **<0.1×** where Javis rounds to 0.0×.
- The page behind the drawer isn’t blurred, and dates in the form are written as year, month, and day.
- **Change** appears beside the account only when there is another account to choose.
- The bars of the history stack their services in the order of the legend. Javis puts top-ups on top.
- Rust asks **Discard changes?** before it closes a changed form.
- The selected tab of a switch has no outline.

## Windows Subscriptions settings

Open **Settings → Subscriptions**. I matched the section with the Javis v0.108.0 source:

| Javis control | Rust |
| --- | --- |
| Section summary | **None yet**, or the active count and monthly total |
| Services | One card with a heading for each service: its logo, how many plans it has, and their monthly total |
| **+** beside a service | Adds another account there. A service of your own keeps its name and color |
| Rows | The account, then the plan and its renewal or end date, with the price at the right |
| Top-up rows | This month’s total and the last date |
| **Ended** | Shows the plans that have ended, dimmed. They are hidden at first |
| Edit | A click on a row opens its form there, and another click closes it |
| Delete | In the form. It needs a second click within four seconds, and a double-click does not delete |
| Add subscription | Opens the form under the button with the same fields, notes, and messages |
| No records | **No subscriptions yet**, with the total hidden |
| Total | Active plans per month plus this month’s top-ups |

An edit or delete changes only its own plan, and drawing the section saves nothing. If another window has an edit open, the buttons stay disabled here. Leaving the section closes an open form without saving it.

These parts are still different:

- Both apps list the accounts of the signed-in tools. A record in Rust keeps the account’s key or the name you gave it. It never keeps an email address, because every device with the list can read it. Javis keeps the address too.
- Dates in the form use YYYY-MM-DD in Rust.
- Rust keeps the note above the list and the two buttons below it that open the full pages.

![Rust and Javis v0.114.0 side by side: the subscriptions in Settings, grouped by service.](assets/windows-matched/subscriptions-settings.jpg)

### One list for two devices

I connected both apps to a Hub that already had two plans from another device. This profile had one of its own. Rust first asks whether to share the list, because every device with the secret can read and change it. Javis v0.114.0 shares it as soon as it connects. Then both ask what to do with the plan that is only on this device. [How the list is shared](WINDOWS_SUBSCRIPTIONS.md#one-list-on-every-device)

![Rust and Javis v0.114.0 side by side: the question whether to share the subscriptions, and what to do with a plan that only this device has.](assets/windows-matched/subscriptions-shared.jpg)

**Open subscriptions** and **Open top-ups and balances** go to the full pages. Settings opens on this section again when you come back. For a capture with a generated profile, start the app with `--benchmark` and send `settings-subscriptions` on standard input.

## Windows Multi-device Sync settings

Open **Settings → Multi-device Sync**. **Sync method** chooses between **Local only**, **Connect to a hub** and **Host hub on this device**. One method runs at a time, and **Local only** is the default. I compared the section with the Javis v0.108.0 source and checked it with loopback Hubs.

| Setting | Rust | Javis v0.108.0 |
| --- | --- | --- |
| Hosted address | This PC only each time you choose the method, until you save a LAN or Tailscale address | Every network adapter |
| Default port | 17324 | 17321 |
| Hub secret | Required, and hidden until you choose **Show** | Optional for a client, shown in the host panel |
| Local usage | Off for each saved Hub until you turn it on | Sent while connected |
| Session usage | Off until you turn it on, and its times, models and costs are a second choice | Sent while connected |
| Model aliases and custom pricing | By hand under **Shared settings**, or kept in step once I choose which values win | Synced automatically once enabled |
| iCloud Drive | Unavailable on Windows | Unavailable on Windows |

Device icons and a Hub build check came after this comparison. Rust checks the build when I ask. [PR #608](https://github.com/The-Minion-oOo/token-monitor-rust/pull/608) A profile that already hosted a Hub and connected to another one shows **Host hub on this device** and keeps both until you choose another method.

## Windows Plugins settings

Open **Settings → Plugins** to turn plugins on, pause them, and configure them. I compared the list and the Quota alerts panel with the Javis v0.108.0 source.

| Item | Rust | Javis v0.108.0 |
| --- | --- | --- |
| Adding a plugin | Quota alerts, Model Intelligence, and OpenAI API Credits are built in, each with a switch that is off at first | Installs a package from its catalog or a file after you trust it |
| Code of a plugin | Part of the app | Comes with the package and runs in the app |
| Quota alerts delivery | Windows notifications for every provider, also in the background, off until you turn them on | Desktop notifications, with a background switch |
| Removing a plugin | The switch keeps its choices and files. **Delete saved data** removes them | Uninstall, with a choice to keep the data and placements |

The Discover catalog, custom sources, automatic updates, folder import, plugin diagnostics, and version rollback are left out in Rust. [Plugin compatibility](PLUGIN_COMPATIBILITY.md)

### Model Intelligence

For this comparison I installed the same package, Model Intelligence 0.1.0, in both apps from a file. The plugin is built into Rust now, with the same page. Javis ran v0.114.0. Its code runs inside the app, so Javis asks whether you trust it. Rust draws the page itself and asks what the page may do: look for newer scores online, and use your totals by model. Both stay off until you agree.

![Rust and Javis v0.114.0 side by side: the question before Model Intelligence is enabled.](assets/windows-matched/model-intelligence-questions.jpg)

I captured the page at 1180 × 1100 in Dark with the same generated usage, first with every model and then with **My models**. Neither app had a network connection, so both show the scores of the package and say that no update is available. That note goes away with the next check that works. The ranking, the comparison, and the estimated cost have the same numbers.

![Rust and Javis v0.114.0 side by side: the Model Intelligence page with all models and with My models.](assets/windows-matched/model-intelligence.jpg)

These parts are still different:

- Rust looks for newer scores only after you allow it. Until then there is no check that could fail, and no note. Javis always looks for them.
- After a failed check, Rust tries again within an hour and Javis within 15 minutes. The question before the plugin starts promises at most one check an hour, so I keep that.
- The columns of the table are up to ten pixels apart, because each app spreads the free width in its own way.

## Windows main window header and footer

Every local view now has the same header, with the title mark, the date tabs, the total, and its cost. A test compares the number with the view's own total. Pages without a date range show the total for the range chosen last. Sessions read from a Hub keep the plain title row, because the local total does not describe them.

I compared both apps in Light and Dark at 480 × 900 with the same generated usage. Javis ran v0.109.0. Both windows had an opaque background.

| | Javis v0.109.0 | Rust |
| --- | --- | --- |
| Home, Light | ![Javis Home in Light mode](assets/windows-matched/shell-home-javis.jpg) | ![Rust Home in Light mode](assets/windows-matched/shell-home-rust.jpg) |
| View menu, Dark | ![Javis view menu in Dark mode](assets/windows-matched/shell-menu-javis.jpg) | ![Rust view menu in Dark mode](assets/windows-matched/shell-menu-rust.jpg) |

- **Dashboard** at the end of the view menu opens the separate window. The Dashboard view in the main window is called **Overview**, and it leaves the total to the header.
- An outline marks the control with the keyboard focus. After a click on a date tab or in a menu there is none until the next key press.
- The active middle date tab opens the list of ranges. The arrow keys, Home, End, and Escape work there and in the view menu.
- The view button goes to the next view. The arrow beside it, a right-click, or holding the button opens the menu.
- **Refresh** turns while a scan runs, then shows a green or an error state for a moment. Its tooltip has the time of the last refresh. A refresh without a reply for two minutes ends as failed. In Settings it reads the usage again, whichever view is behind.
- The title shows the average output rate for the range under the pointer. The footer can show the live rate. [Live token rate](WINDOWS_LIVE_RATE.md)
- Totals count up, bars grow, and names that are cut off scroll under the pointer. Each ends by itself. While another window has focus, new totals and bars show at once. With Windows animations off, a cut-off name shows in a tooltip instead.
- New profiles use the Javis order and hide **Status**. Existing profiles keep their order, hidden views, and last view, also when the views were never changed.

These parts are still different:

- Rows without a price show a dash, where Javis shows $0.0000.
- Javis repeats the first date under a trend with two days of usage. Rust leaves the middle date out.
- The Rust view menu also has **Overview**, **Plugins** and **Top-ups**.
- In these captures the live rate covers this device only. It can now include the other devices on a Hub.

## Windows Home sections

Home has every section that Javis v0.109.0 has: **Limits**, **Tools**, **Models**, **Sessions**, **Devices**, **Activity**, **Trends** and **Subscriptions**. I compared both apps in Light and Dark at 380 × 1340 with all sections shown, the same generated usage, and an opaque background.

| Theme | Javis v0.109.0 | Rust |
| --- | --- | --- |
| Light | ![Javis Home with every section in Light mode](assets/windows-matched/home-sections-javis-light.jpg) | ![Rust Home with every section in Light mode](assets/windows-matched/home-sections-rust-light.jpg) |
| Dark | ![Javis Home with every section in Dark mode](assets/windows-matched/home-sections-javis-dark.jpg) | ![Rust Home with every section in Dark mode](assets/windows-matched/home-sections-rust-dark.jpg) |

- New profiles use the Javis order, with **Tools** and **Devices** hidden. A saved layout keeps its order and hidden sections, and the three new sections appear at its end.
- Tools, Models, Sessions and Devices each have their own row count, from 1 to 50. The heading and rows open the matching view.
- **Subscriptions** shows the next charges and plan ends, and takes no space until there is a record.
- **Main → Sessions view** and **Main → Home** have the compact or detailed session display, the session titles switch, and used or remaining context. [Home settings](WINDOWS_HOME.md)
- Headings, rows and the space between sections have the same height as in Javis. In these captures the Limits rows start 2 px lower in Rust, and so does everything after them. I have corrected the heading and the top of Home since.
- With no session running, I counted no frames in 100 seconds, with every section shown and with every section hidden. With the window hidden there were none in 60 seconds.

These parts are still different:

- Rust shows the number of unpriced tokens beside the cost. In these captures it still writes **Claude Code** where both apps now say **Claude**.
- Turning session titles off in Rust also stops sending them to a Hub. Javis has a separate choice for that. Titles that a Hub already has stay there until they are removed on the Hub.

Both apps ran without a network and show the same generated limits. Rust read them from the generated Codex sessions, and Javis from a stand-in for the Codex command.

## Windows Devices, Trends and Status views

These views are in the main window. I compared each with Javis v0.109.0 at 480 × 900, in Light and Dark, with the same generated usage and an opaque background.

| View | What it shows |
| --- | --- |
| **Projects** | One line per project with its tokens and cost, and a bar split by tool color. The parent folder appears only when two projects share a name |
| **Devices** | A row for each device with its name, tokens and cost, and a bar. Open a row for the tools and models it used in the range |
| **Trends** | Daily bars for the chosen range, or monthly bars for long ranges, above active days, current streak, active time and the peak day. The arrow opens the Dashboard window |
| **Status** | Provider, status label, headline, then the affected parts, incidents, maintenance and age. A row opens the provider's status page |

| View | Javis v0.109.0 | Rust |
| --- | --- | --- |
| Projects, Month | ![Javis Projects for the month](assets/windows-matched/main-projects-month-javis.jpg) | ![Rust Projects for the month](assets/windows-matched/main-projects-month-rust.jpg) |
| Trends | ![Javis Trends for the last seven days](assets/windows-matched/main-trends-javis.jpg) | ![Rust Trends for the last seven days](assets/windows-matched/main-trends-rust.jpg) |
| Devices, row open | ![Javis Devices with one device open](assets/windows-matched/main-devices-javis.jpg) | ![Rust Devices with one device open](assets/windows-matched/main-devices-rust.jpg) |
| Status | ![Javis provider status](assets/windows-matched/main-status-javis.jpg) | ![Rust provider status](assets/windows-matched/main-status-rust.jpg) |

The device name and the provider statuses in these captures are generated. Each project was used with both Claude Code and Codex, and both apps show it as one line.

**Trends** replaces the Trends tab inside the Dashboard view. The chart by tool or model, K-line, filters and **Exact daily counts** are in the separate Dashboard window.

These parts are still different:

- Projects marks a cost as **(partial)** when some of its tokens have no price, and shows the number of unpriced tokens beside the total. Javis shows only the priced amount. Rust also has a search button there.
- A device uses its computer name, or the **Device ID** chosen in Rust. Windows, macOS, and Linux have their own marks.
- Usage from other devices on the Hub this PC hosts can appear up to 30 seconds late. Refresh shows it at once, and asks a connected Hub again as in Javis.
- A device without a reading isn’t in the total. Rust says so under the total, as in the Dashboard.
- Trends goes back 12 whole months at most, and puts the number of unpriced tokens beside the cost.
- The age in Status reads **just now** or minutes and hours, where Javis counts seconds.
- **Degraded** is orange in Rust and yellow in Javis, where it is hard to read in Light.
- For a provider without an incident, the Status headline names the first affected part. Javis shows the page’s own summary there.

For a capture with a generated profile, start the app with `--benchmark` and send `devices`, `trends` or `provider-status` on standard input.

## First setup

I compared the first setup with Javis v0.114.0. Both apps started with an empty profile and the same generated usage of six tools, in windows of 680 × 520 at 100% scaling. The picture has every step in Dark mode and the last one in Light mode. The window is see-through, so I drew both captures over the same color.

![The four steps of the first setup in Dark mode and the last one in Light mode, Rust on the left and Javis v0.114.0 on the right](assets/windows-matched/first-setup.jpg)

The steps, texts, choices, places and sizes are the same. These parts are still different:

- The app icon is my own.
- In this picture Factory Droid shows a letter. It has its logo now.
- **Launch at login** is gray in the picture, because a generated profile doesn’t touch Windows startup. An installed app can change it.
- In Light mode, the light behind the drawn main window and dock is white here and has a gray edge in Javis.

For a capture with a generated profile, start the app with `--benchmark` and send `replay-setup`, then `capture-setup` with a file path on standard input.

## Yearly recap

I compared the recap with Javis v0.114.0. Both apps read the same generated year of 230 active days, with 1180 × 760 windows in Dark and Light, one run in Japanese and one at 720 × 640. I looked at every scene in pairs. The figures, scenes, order, texts and timing are the same, and the saved cards match in 4:5, 1:1 and 16:9. The names in the pictures are made up. [How the recap works](WINDOWS_RECAP.md)

![Four dark scenes of the recap, Rust on the left and Javis v0.114.0 on the right](assets/windows-matched/dashboard-recap-scenes.jpg)

![The last scene with the card in Dark and Light mode, Rust on the left and Javis v0.114.0 on the right](assets/windows-matched/dashboard-recap-card.jpg)

| State, 1180 × 760 | Javis v0.114.0 | Rust release build |
| --- | --- | --- |
| Playing | 32% CPU, 9.4% GPU, 396 MiB | 6.5% CPU, 3.0% GPU, 150 MiB |
| Paused | 18% CPU, 6.6% GPU, 358 MiB | 0.1% CPU, 0% GPU, 151 MiB |
| Finished | 11% CPU, 1.1% GPU, 419 MiB | 0.1% CPU, 0% GPU, 165 MiB |
| Dashboard closed | 12% CPU, 1.0% GPU, 332 MiB | 0.1% CPU, 0% GPU, 154 MiB |

These are single runs of 30 to 50 seconds on my PC, with each app in a hidden desktop. CPU is a share of one core, GPU is the sum of the engines Windows reports, and memory is what only that app’s processes use. Before its first recap the Rust app used 114 MiB with the Dashboard closed. After a visit the app’s data and glyphs are gone again. The process still keeps about 15 to 35 MiB more than before: partly free space in its heap, and the rest outside the heap. The amount changes from visit to visit, but it didn’t keep growing over seven in a row. Javis’s other work, such as collecting usage, is in his figures too, so the rows show the whole app and not the recap alone.

These parts are still different:

- The longest single run appears in the active time chapter only here. In the Javis run it was missing, although his texts have it.
- Words fade in without the short blur that Javis gives them.
- Digits made of particles use Segoe UI Semibold, where Javis uses the bold face. Chinese, Japanese and Korean headings are in regular weight.
- If the graphics card can’t draw the particles, Javis shows a plainer picture with fewer marks. The Rust page shows the words alone.
- Titles of sessions from other devices aren’t shown. Javis shows them when the Hub shares titles.
- The times, models and costs of sessions and the names of projects are each only sent after a separate choice. Javis sends them by default.

## Terminal dashboard and setup

I ran `token-monitor-agent` and the `tm` command of Javis v0.114.0 in a console of 104 columns, each as a Hub that also adds the usage of its own computer. Both read the same generated usage. The pictures are drawn from the characters and colors that each program wrote. [Headless agent](HEADLESS_AGENT.md)

![Rust and Javis v0.114.0 side by side: the terminal dashboard of the Hub and of this device.](assets/windows-matched/terminal-dashboard.jpg)

Since then, the agent sends the days to a Hub too, so its Hub has the 30-day chart when only agents report. The Hub also keeps the build, processor and app version of a device and counts all devices beside the ones that are live, and the average says whether it is of a day or a month, as in Javis. The pictures are from before that.

Both setups ask for the role, who can connect, the port, the secret and the name of the device. I left both without saving.

![Rust and Javis v0.114.0 side by side: the questions of the terminal setup.](assets/windows-matched/terminal-setup.jpg)

- Both let you choose the role, who can connect and the secret with the arrow keys. In Rust a number works too, and `setup --plain` asks for numbers line by line, as in the picture. Yes, no and the language are typed, in the seven languages of the app. Javis also marks each step in color.
- A Hub in Rust always has a secret. In Javis it is optional when only this computer can connect.
- Javis downloads price lists every hour for its costs. Rust uses the lists that the desktop app has saved and downloads none. [Prices](HEADLESS_AGENT.md#prices)
- Rust asks for the Tokscale program and the time between updates. Javis brings its own scanner and has a choice for the default tools.

## Windows Settings look

I compared Settings and the main window with the Javis v0.108.0 styles and with captures of Javis v0.109.0. Both apps used the same generated usage in isolated profiles, at 480 × 900 with the text at the same size. The Rust window had **Glass** at 100, so the background was opaque.

| Theme | Javis v0.109.0 | Rust |
| --- | --- | --- |
| Light | ![Javis General settings in Light mode](assets/windows-matched/look-general-javis.jpg) | ![Rust General settings in Light mode](assets/windows-matched/look-general-rust.jpg) |
| Dark | ![Javis Appearance settings in Dark mode](assets/windows-matched/look-appearance-javis.jpg) | ![Rust Appearance settings in Dark mode](assets/windows-matched/look-appearance-rust.jpg) |

- Text uses the Consolas installed with Windows, with its own bold face for headings. The token total uses Segoe UI Semibold. If a font is missing, damaged, or larger than 32 MiB, the app uses Hack, which is built in and also has the arrows and shapes that Consolas lacks.
- Session titles, projects, devices and models can be in any script that an installed font covers. The app opens such a font only when a text first needs it, for example Microsoft YaHei, Yu Gothic, Malgun Gothic or Nirmala UI. Chinese, Japanese and Korean use the font for the app’s language first, then those for the languages set in Windows. Emoji have one color, and one made of several, such as a person at a laptop, shows its parts. In Javis they are joined and in color. In Arabic and Hebrew the letters are right, but a title of several words shows them from left to right.

| Theme | Javis v0.109.0 | Rust |
| --- | --- | --- |
| Dark | ![Javis Sessions with titles in several scripts](assets/windows-matched/sessions-scripts-javis.jpg) | ![Rust Sessions with titles in several scripts](assets/windows-matched/sessions-scripts-rust.jpg) |

- Icons are drawn from the same open icon sets as Javis, and a few are his own. The app’s third-party notices list where each one came from, with the Token Monitor license.
- Each section uses the same cards, switches, segmented choices, menus, and muted notes. **Models and pricing** is now part of **Collection**. The Discord application ID is under **Application ID and details**.
- **Main Window**, **Edge**, **Bubble**, and **Tray** share one row, and the dot shows which surface is on.
- Estimated costs use the decimals of their currency, grouped thousands and no currency code, as in Javis v0.113.0. An estimate too small for that shows `$0.00`, with the amount in its tooltip. Exports and the prices you enter for plans and top-ups are unchanged. [Display currency](WINDOWS_DISPLAY_CURRENCY.md)
- **Refresh** appears beside the Settings button when the pointer or keyboard focus reaches it, and stays there while Settings is open.

These parts are still different:

- Main follows the Javis order. Rust has an extra **Overview** and keeps a separate page for top-ups.
- General has no automatic download of updates.
- **Import** is a separate section at the end, because Javis has nothing like it. The provider status choices are in **Main → Status**, as in Javis. The window also has a maximize button.
- Multi-device Sync lists every device without a disclosure. An empty **Device ID** gives a random ID in Rust and the computer name in Javis. **Share local usage with this Hub** and **Address** are only in Rust. The rest of the page follows Javis: the type of the Hub shows by itself, a host has the way to pair a phone first, by QR code or by hand, and rare choices are under **Advanced** and **Additional sync**. The QR code and one Hub on the home network and Tailscale together are only in Rust.
- Plugins has no **Discover** tab or **Build a plugin** guide, and a plugin’s settings open without the tabs above them.

Settings text follows the chosen language. I reused the Javis wording in all seven languages where the text is the same, and wrote the rest. Home, Sessions, the Codex accounts, the Edge Dock, the tray menu and its hover text follow the language too. Tests draw the sections in every language at the largest text size inside a 340-point window. They leave out Tray, shortcuts, exports, and hosting a Hub, so I checked those in Japanese and Spanish captures.

The ring beside a running session moves ten steps a second, where Javis moves it 30. It turns only while the window has focus and the row is on screen, because each step draws the whole window again. It holds still in the background, when Settings covers it, and when Windows animations are off.

For a capture with a generated profile, start the app with `--benchmark` and send `capture <full path>.png` on standard input. The app saves its own frame, so the window can stay behind others or on another desktop. It only writes new files.

## Windows Light comparison with v0.114.0

I opened both apps in Light mode with the same generated Codex and Claude Code logs, the Day range, and 100% Windows scaling. The main windows were 540 × 760 and the Dashboards were 1180 × 760. Home showed 2,100 tokens in both. The blue icon identifies the Rust window and Dashboard.

| Javis v0.114.0 | Rust |
| --- | --- |
| ![Javis Home in Light mode](assets/windows-v114/javis-home.jpg) | ![Rust Home in Light mode with the blue app icon](assets/windows-v114/rust-home.jpg) |

| View | What the comparison showed |
| --- | --- |
| Home | Both showed 1,260 Codex tokens, 840 Claude Code tokens, 182 active days, and a 5.1K peak. |
| Tools and Models | The counts and list order matched. Rust counted 1,260 tokens as unpriced. Javis showed $0.00 on the Codex row. |
| Projects | The named project showed 1,260 tokens in both. Rust also showed Claude's 840 tokens in Unassigned. Both counted them in the Day total. |
| Sessions | Both showed the same two sessions and call counts. The Claude session showed 840 tokens, four turns, and $0.01. Rust also has a session totals section. |
| Limits | With all providers off, Javis hid Limits from its view menu. Rust showed where to enable the first provider when I opened Limits directly. |
| Dashboard | Both showed 13 messages. The Claude session drawer showed 840 tokens and $0.01 in both, and Rust also showed the 600 input and 240 output tokens. [Javis drawer](assets/windows-v114/javis-dashboard-drawer.jpg) · [Rust drawer](assets/windows-v114/rust-dashboard-drawer.jpg) |

I measured both Appearance font dropdowns at 25 pixels high and 42 pixels apart in both apps. The previous Rust spacing was 35 pixels. The expanded Rust Settings panel leaves the 2,100-token Home total in view. [Javis Appearance](assets/windows-v114/javis-appearance.jpg) · [Rust Appearance](assets/windows-v114/rust-appearance.jpg)

I selected Monospace for the display font in both profiles. The reset control is centered on the font row. It restored App default and left the interface font and 2,100-token total in place. [Rust before reset](assets/windows-v114/rust-font-reset.jpg) · [Rust after reset](assets/windows-v114/rust-font-reset-result.jpg)

In AI Tool Limits, the labels of two paused DeepSeek accounts are 44 pixels apart in both apps at 100% scaling. [Javis managed accounts](assets/windows-v114/javis-managed-accounts.jpg) · [Rust managed accounts](assets/windows-v114/rust-managed-accounts.jpg)

The subscription picker showed six columns at 540 × 760. The Claude form was 578 pixels high in Javis and about 580 in Rust, down from 608. [Javis form](assets/windows-v114/javis-subscription.jpg) · [Rust form](assets/windows-v114/rust-subscription.jpg)

### Current Rust captures

| View | Capture |
| --- | --- |
| Home at 340 × 520 | [Rust compact window](assets/windows-v114/rust-home-compact.jpg) · [Javis compact window](assets/windows-v114/javis-home-compact.jpg) |
| Dashboard at 1180 × 760 | [Dashboard and the activity summary](assets/windows-v114/rust-dashboard.jpg) |
| Data export | [Today, This Month, All Time, and daily totals from the All ranges option](assets/windows-v114/rust-export.jpg) |
| Setup | [First step in a fresh profile](assets/windows-v114/rust-setup.jpg) |
| Updates | [Update notice from a local fixture feed](assets/windows-v114/rust-update.jpg) |
| Main settings | [Default view order in a new profile](assets/windows-v114/rust-view-order.jpg) |
| Model Intelligence | [Dashboard with generated model scores and prices](assets/windows-v114/rust-model-intelligence.jpg) |

All Time in Rust includes local logs older than 2024 when they are available. These comparisons use generated data. The separate Windows checklist tracks real provider sign-ins, assistive technology, and physical display checks. [Windows acceptance](WINDOWS_DESKTOP_ACCEPTANCE.md)

### Matched Home replay

I ran three fresh profiles per build with the same 3,160 generated sessions, the pinned Tokscale 4.27.1 binary, and a 340 × 650 Home window. The median cold start to Today was 3.728 seconds in Rust and 5.197 in Javis. Once Home had settled, app CPU was 0.125 and 0.094 seconds per minute, respectively. Neither scanner started during the settled or hidden measurements. All six runs showed 28,000 tokens, then 28,140 and 28,350 after the new replies.

![Median Windows Home processor time for the app and scanner in each of the three phases.](assets/windows-v114/windows-home-processor-time.png)
