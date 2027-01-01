# Searchable session history on Windows

The verification and benchmarks below come from the first session history release. [Current visual pass](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_SESSIONS_VISUAL.md) · [Windows session details](WINDOWS_SESSION_DETAILS.md)

Choose **Sessions** in the view menu, or **Open View → Sessions** in the tray menu. Search by title, project, model, session ID, or local date. A search matches every word regardless of case. Pick a date range at the top and a tool at the bottom. Use **Newest** to switch to **Most tokens**. Open **Search sessions** next to the period cost. With the field focused, Escape clears a query and Escape on an empty field returns focus to the search button.

Open a result to see its ID, projects, models, and token breakdown. Press Escape from details to return to the list. If the session still matches the filters, keyboard focus returns to its row. Each date range lists the sessions used in it, with only the tokens, calls, and cost from that range. Reasonix sessions follow their last activity and keep their whole total. After midnight the ranges stay on the previous day until the next scan finishes. The token breakdown covers the whole session.

A mark on the tool’s icon shows a session that is running or waiting for you. A Claude session also counts as running while one of its subagents still works in the background. CodeBuddy and WorkBuddy sessions stay marked between tool steps, and their subagents have rows of their own. For a tool whose log doesn’t say when a turn ends, a session counts as running for ten minutes after its last use. Grok Bot sessions never do, because their usage can arrive long after they are done. A Codex or Claude Code session that T3 Code runs also shows that it waits for an approval or an answer. Rows give the latest model, the number of other models, and the reasoning effort, followed by the time, calls, cache hits, and output speed. Point at the model for the tokens of each one. A session without a title uses its project’s name and shows its ID on a line below. Claude Cowork sessions use the title and the project folder you chose in Claude Desktop. While a session of Codex, Claude Code, DeepSeek Harness, Grok, WorkBuddy or CatPaw is active, a meter shows how much of its context window is used. Antigravity sessions have it when T3 Code runs them. It changes color when 30% is left and again at 10%. **Cache 5m** means Claude’s prompt cache lasts about five more minutes. Claude Code doesn’t save its window size, so the meter uses the usual size for the model.

**Settings → Main → Sessions** has two choices. **Context gauge shows** switches the meter between what is used and what remains, and its color always follows what is left. Turn **Show session titles** off to leave titles out of Home, Sessions, the Dashboard and search. Home and the Dashboard then name a session by its project, and Sessions by its tool and model. This computer also stops sending titles to a Hub and doesn’t show the ones other devices share. Titles that a Hub received earlier stay there until you remove them. If the saved choice can’t be read at a start, titles stay hidden, Settings says so, and Token Monitor reads it again.

Subagents share a row with the session that started them. Codex’s automatic reviews and Grok Bot activity have a row each. Open such a row to see its sessions. Choosing a tool adds its subtotal, share, and cost above the list.

Session history loads when you open the view. It uses the raw and archived logs that Tokscale can still read. It also lists deleted sessions the app has saved, marked **Archived**. The index stays in memory. A Hub gets this computer’s sessions only after I turn that on. One scan covers every date range. It stops after two minutes, or after five for all dates, or when the report passes 280 MiB. When a refresh fails, the last successful results stay visible with an error.

For Codex Work tasks with no Codex transcript, Sessions shows the recorded usage updates as **Model attempt**. Antigravity reply previews keep up to 8,192 UTF-16 units per reply. Long sessions shorten the previews when they reach the shared text budget.

![Sessions list with token totals and recorded activity for two generated sessions.](assets/windows-matched/sessions-rows-rust-light-wide.jpg)

[Earlier window captures](assets/windows-sessions.jpg) · [Previous Sessions overview](assets/windows-final-sessions.jpg) · [Search controls comparison](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#windows-sessions-search-and-sort-controls)

[Original search benchmark graphic](assets/windows-session-history.svg)

## Compare with Javis

In Javis v0.108.0, choose **TOTAL**, switch to **Sessions**, and open **Search sessions**. Javis searches the rendered session metadata, including available titles, activity labels, and models. Rust has one dedicated history view with project, model, ID, and activity date search. Both use case-insensitive search and match every word entered. [Javis search fields and matching](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/renderer/sessionRows.js)

## Verification

- Searched two fixture sessions from October 7, 2026, one per tool. Adding `sonnet` narrowed the results to the Claude Code session. The Windows view showed 150 input and 60 output tokens for its model.
- Kept the search open while writing a new Codex session and saw its result count change from zero to one. Reopened the app and found the older sessions and the new one again.
- Verified workspace-split rows combine into one session per tool. Sessions without a project use their ID, and sessions without a timestamp show **No activity date**. Project labels stay out of the Rust usage archive and Android snapshots.

## Search replay

Both Windows apps matched 1,580 sessions for each model query and zero for the unmatched query. Each app used three isolated profiles on the same 3,160-session fixture and the same pinned Tokscale scanner.

| Median | Javis v0.108.0 | Rust with session history |
| --- | ---: | ---: |
| Open the view and show the first filtered list | 2.95 s | 0.60 s |
| Matching query after the list loaded | 123.2 ms | 13.6 ms |
| No-match query after the list loaded | 32.0 ms | 12.5 ms |

The opening measure starts once the app is showing Today and includes navigation to the session view and applying the first filter. The loaded measurements cover 18 matching and 18 unmatched queries across the three runs per app. The harness observes the result count through the released Electron renderer and the Rust view’s benchmark event. [Search run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_session_search_results.json)

```powershell
foreach ($engine in 'electron', 'rust') {
    uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_session_search.py $engine `
        --runs 3 --output "$env:TEMP\session-search-$engine.json"
    if ($LASTEXITCODE -ne 0) { throw "$engine session search failed" }
}
```

## Large Windows replay

I repeated the standard Windows workload with Sessions closed. Both builds used the same pinned Tokscale executable and the 3,160-session fixture on Windows build 26300. Each app completed eight launches with an empty profile, eight with a saved profile, and two replays of eight new turns. Every Today result matched. The Rust run also verified Yesterday, This Month, and Last 30 Days.

| Median | Javis v0.108.0 | Rust with session history |
| --- | ---: | ---: |
| Fresh profile to Today | 4.90 s | 3.66 s |
| Existing profile to Today | 2.01 s | 0.34 s |
| New turn to Today | 2.76 s | 2.06 s |
| Private memory, open | 771 MiB | 121 MiB |
| Private memory, hidden | 615 MiB | 124 MiB |

Open memory covers the complete app process tree with the Javis dashboard or the Rust Today view visible. Median readiness for the additional Rust ranges was 10.46 s with an empty profile and 0.34 s with a saved profile. The slowest update took 2.91 s on Javis and 3.82 s on Rust. In the two 20-second hidden samples, Javis used 1.55 and 2.21 CPU-seconds per minute, and Rust used 5.32 and 12.19. These runs show the startup and memory gains alongside uneven update latency and higher background CPU in Rust. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_session_history_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_session_history_rust_results.json) · [Large replay setup](../benchmarks/README.md#repeat-the-replay)
