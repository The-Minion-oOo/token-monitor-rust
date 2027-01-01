# Windows dashboard and project views

Choose **Overview** in the view menu for the activity in the chosen range. **Dashboard** at the end of that menu opens the separate window. There, **Trends** shows tokens or cost by tool or model for 7, 30, or 90 days, 1 year, and All. All starts at the first day Trends receives. For this PC that is at most 370 days back, which is also how many days Javis collects. Use **Search options** to choose tools or models, and switch between Bars and K-line. Click a legend row, or focus it and press Enter or Space, to isolate one series. **Daily Breakdown** lists 60 days per page with the top tool, tokens, cost, and change from the day before. Hover over a day for its exact token counts, or select it to open its tools or models in the drawer. [Matched Trends captures](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#dashboard-trends-toolbar)

**Recap** in the separate window tells a year of usage as a short animation, with a card to save or copy. [Yearly recap](WINDOWS_RECAP.md)

In the separate Dashboard’s **Settings**, use **Display mode** to choose Normal window, Floating above apps, or Desktop pinned. Desktop pinned keeps the Dashboard at its current position and size. The Dashboard saves this setting separately from the main window.

**Background** follows the main app by default. You can choose Solid, Acrylic, Mica, Mica Alt, or Accent Blur for the Dashboard. Available materials depend on Windows and its transparency settings.

Choose **Cost** to see verified daily estimates for the selected range. If a retained day has no source pricing, its token count stays in the ledger, its cost shows a dash, and K-line leaves it out. When only part of a day has prices, the chart, legend, and ledger all use the priced part, and its cost starts with ≈. Hover over the day to see how many tokens have no price. [Matched daily cost captures](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#dashboard-trends-daily-cost)

Choose **Projects** in the view selector at the bottom of the window to see usage from the logs currently available to Tokscale. Choose Day or Total in the header. Click the selected middle range again to choose This Month, Yesterday, This Week, Last 7 Days, or Last 30 Days. Use **Search projects** to open the search field and filter by project name or workspace path. Open a project to see its usage breakdown below the row. Use **Tools** or **Models** in the footer to switch the details and usage bars. The app remembers the selected breakdown. [Matched Projects details](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#windows-inline-project-details) A project is named after its folder. Folders with the same name are one project, as in Javis’s app. Every tool that worked in the folder adds to the same project, and linked Git worktrees count toward their repository, including worktrees removed after the app has seen them. The app keeps those links in `project-roots.json` with its local history. It only follows a worktree on a local drive or in a running WSL distribution. When the scanner cannot tell the folder, the app reads it from the session transcript. Different folders with the same name stay separate, and usage without a known folder appears under **Unassigned**. The estimate under the token total covers the selected period, including Unassigned usage. Search filters the rows while keeping the period totals. When only part of the usage has prices, the estimate shows the known cost and the unpriced token count. [Matched Projects estimates](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#windows-project-period-estimate)

Trends can include totals retained after a source log disappears. Project attribution uses the available logs, so the two views can show different totals for the same dates.

Overview shows the token breakdown and live velocity, with the total above it. Select the velocity reading to switch between output tokens per second and total tokens per minute. Home and the Dashboard share the unit. The line covers the last five minutes, and the rows below it show each model's rate. Select a workspace, then a session to open its recorded replies. Open **Activity** from Overview, or select a day in Home’s heatmap to open the calendar on that day.

In the separate Dashboard, **Live Flow** links this computer to its workspaces and sessions, or to its tools and models when session details aren't available. Each workspace bar is split by tool. Point at a card to highlight its route and see its largest tools or models. The links of active sessions move only while the window has focus.

Switch to **2D** for a rolling year of activity. Choose **Tokens** or **Cost**, and point at a day for its totals and top tool. Open a recorded day to see its usage by tool, and by model when the logs name them. The stage and metric are saved independently of the Overview date range.

Choose **3D** to view the same history as a skyline. Drag to orbit, scroll or drag with the right or middle button to pan, and use Ctrl-scroll to zoom. Use **Reset view** to return to the default camera. **Top tool** colors each active tower by the tool with the most tokens on that day.

In the separate Dashboard's **Tokens** usage bar, saved input, cache, and output counts stay available after a source log disappears. Older totals without saved category counts appear under **Unclassified**.

The separate Dashboard’s history summary shows total tokens, estimated cost, active days, current streak, active time, peak-day tokens, top model, and messages. It stays on the same history when you change the Overview date filter. The mark beside the cost shows how many tokens have no price. The figures use available local logs, and the top model uses the last 370 calendar days.

**Attribution** follows the Overview date filter. Switch between Tokens and Cost, or show tools or models on their own. Tools show how many sessions used them, without background runs. Open a row to see its share, cache hit and token categories, its related tools or models, and the sessions that used it most. Retained tool counts can remain available after their model or pricing details are gone.

Use **All**, **Running**, **Workspaces**, or **Devices** below Overview to see work for the selected date range. Session rows show the state, model, effort, and the context window or prompt cache of recent work. Subagents, Codex reviews and Grok bot activity share one row as they do in **Sessions**. Workspaces use the available local logs and show their tools and active sessions, and Devices shows this computer.

Every row opens in a drawer over the Dashboard. A group lists its sessions with their full titles, and opening one leads back to the group. Press Escape or select the page behind to close the drawer. Keyboard focus returns to the row.

![Dashboard Overview showing totals, token categories, velocity, and workspace sessions.](assets/windows-dashboard-overview/rust-dashboard-overview-wide.jpg)

[Matched Dashboard Overview captures](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#dashboard-overview) · [Previous Overview capture](assets/windows-final-dashboard.jpg)

[Earlier window capture](assets/windows-projects.jpg)

[Current Projects and Activity](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#projects-and-activity-navigation) · [Matched Project rows](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#windows-project-row-layout) · [Projects date and search captures](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#windows-projects-date-and-search-controls) · [Matched Trends](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#dashboard-trends-token-charts) · [Original trend and project comparison](assets/windows-dashboard-projects.svg)

## Compare with Javis

Javis v0.108.0 includes a dedicated dashboard with year-long trends and a heatmap. Its project view groups usage and cost across tools and devices. The first Rust version had local trends and project token breakdowns for Codex and Claude Code. Both now cover every tracked tool. Javis combines project rows by their project label. Rust does the same since it follows v0.118.0. [Javis dashboard and project views](https://github.com/Javis603/token-monitor/blob/v0.108.0/README.md#usage-dashboard) · [Javis project grouping](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/renderer/projectRows.js)

## Dashboard and project check

I replayed the 3,160-session fixture with explicit working directories for both tools. The Javis dashboard history and the Rust Trends view agreed over both ranges. Both Today project views attributed the same counts to the same projects.

| Fixture result | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Last 7 days | 137,200 | 137,200 |
| Last 30 days | 553,000 | 553,000 |
| Today · `benchmark` · Claude Code | 16,800 | 16,800 |
| Today · `synthetic-project` · Codex | 11,200 | 11,200 |

In the Rust window, I opened the Claude Code project and checked its 80 sessions and 16,800-token Sonnet row. The Rust replay also checked the project totals under Last 7 days, This month, and Last 30 days. Fixture tests cover two workspace roots with the same name, a session split across multiple workspaces, and unassigned usage. [Dashboard and project run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_dashboard_projects_results.json)

```powershell
foreach ($engine in 'electron', 'rust') {
    uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_dashboard_projects.py $engine `
        --output "$env:TEMP\dashboard-$engine.json"
    if ($LASTEXITCODE -ne 0) { throw "$engine dashboard check failed" }
}
```

## Large Windows replay

I repeated the standard Windows benchmark with the new Dashboard closed. Both apps used the same pinned Tokscale scanner and the 3,160-session fixture on Windows build 26300. Each app completed eight fresh starts, eight starts with a saved profile, and sixteen scripted live updates. Every Today total matched the fixture. The Rust replay also checked Yesterday, This Month, and Last 30 Days.

| Median | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today | 4.73 s | 3.36 s |
| Existing profile to Today | 1.89 s | 0.21 s |
| New turn to Today | 2.67 s | 1.99 s |
| Private memory, open | 772 MiB | 118 MiB |
| Private memory, hidden | 595 MiB | 124 MiB |

Memory covers each app and its child processes. The open sample compares the Javis dashboard with the Rust Today window. In two 20-second hidden samples, Javis used 0.99 and 1.36 CPU-seconds per minute. Rust used 4.18 and 6.49. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_dashboard_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_dashboard_rust_results.json) · [Large replay setup](../benchmarks/README.md#repeat-the-replay)
