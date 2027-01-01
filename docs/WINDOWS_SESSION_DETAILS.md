# Windows session titles and turn details

Open **Home → Sessions** and type part of a Codex or Claude Code session title. The search field also accepts project, model, ID, and local date. Words can be in any order, and a session is also found by the titles of the subagents it started. When nothing matches, **Clear search** brings the list back. Open a result and expand a prompt to see its recorded replies. Logs without a captured prompt start in the **(session start)** group. Use **Newest** to change prompt order, or open **Session totals** for the full usage breakdown. Select the title at the top to return to the results.

A live Claude Code row can open its local transcript before the first recorded reply. A prompt-only transcript shows its saved title and an empty detail. The open detail updates when the matching file appears. [Matched captures](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#claude-code-transcripts-before-usage)

Codex sessions show up the same way. One that Codex started today or yesterday appears as soon as its log says that it runs or waits for me, with “—” instead of a token count. It becomes a normal row with its first recorded usage. This works for the Codex folders on this computer, not for those in WSL.

Codex replies name the tools that ran before them. A prompt counts once when the log holds it both as an event and as a message to the model, and is also found when only the message is there. The instructions and context that Codex adds itself aren’t shown as prompts. Compressed `.jsonl.zst` logs of Codex and Claude Code open like the others once the uncompressed log is gone. Links to attached files are left out of Codex titles.

A Claude Code prompt shows all the text I typed, without the reminders and open files that Claude Code or an editor added. A prompt that is only a picture shows **[image]**, or the number of pictures. Codex puts that in front of the text as well.

CodeBuddy, WorkBuddy, and DeepSeek Harness sessions show the title that is saved in their log. In CodeBuddy and WorkBuddy, a name I chose comes before a generated one. A session of the CodeBuddy extension takes the name of its conversation, and its first prompt when the conversation has no name. Reasonix prompts are shown without the context that Reasonix puts around them.

Some tools keep their titles outside of the logs, and the app reads them there:

| Tool | Where the title comes from |
| --- | --- |
| Cursor | The list of conversations in the app’s own database |
| Grok | `summary.json` in the folder of the session |
| Kimi | `state.json` in the folder of the session, once Kimi or I gave it a name |
| Factory Droid | The session index in `~/.factory` |
| Devin | The database of its CLI |
| ZCode | The database of its CLI, which also says which sessions are subagents |
| T3 Code | Its database, for the Codex, Claude Code and Antigravity sessions it runs |

A name from T3 Code comes before the one of Claude Code. For Codex it only replaces a title that is the first prompt. T3 Code also says which sessions are subagents, and these share a row with the session that started them when both use the same tool.

These files are only read, and only for tools I track. The app looks up sessions that already have usage here, and T3 Code’s running sessions also before their first usage. It gives up on a file after a quarter of a second or when the tool is just writing, keeps the titles it had, and tries up to four times until the file changes. The app never writes to the data. For a database with a write-ahead log, SQLite itself marks in the `-shm` file beside it what is being read, and creates that file if it is missing. The tool can go on writing meanwhile. Cursor keeps its sign-in in the same database, in another table. The app opens the database so that SQLite refuses every table except the list of conversations, and takes only the name from it. Older Cursor versions have no such list, so their sessions show no title.

The titles follow **Show session titles**. Sharing titles with a Hub still sends only the names in Codex’s own index. Databases inside WSL aren’t read for titles.

Each reply keeps its token total and price on the right. OpenCode, Pi, OMP, and Senpi use the cost recorded with each reply. For other tools, and when Pi, OMP, or Senpi recorded none, each reply shows its share of the session’s estimated cost, by tokens. A Claude Code session’s total also covers the subagents it started. That part, and any reply the app can’t read, is on one line above the replies as **Subagents and other usage**, so the line and the replies add up to the session’s row for the selected range. A split price is marked **partial** when some of the session’s tokens have no price. Reasonix reports one cost for the whole session, so its replies show none. The tools a reply used have their own line, which also takes the price when the window is narrow. The session’s latest model and time are at the top, and pointing at a reply shows its own. [Matched reply captures](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#windows-session-reply-token-and-price-layout) · [Current Windows detail layout](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#windows-session-detail-spacing)

Antigravity sessions open too when their conversation is stored on this computer, also those of its CLI, its IDE, Orca and T3 Code. I tested this with generated conversations. If the app can’t find one, the session still shows its totals. Each reply shows how its text starts next to its number, and pointing at it shows more.

When OpenCode compacts a conversation, the tokens for that are listed as **Compaction summary**. They count for the session but not as a reply.

Logs of any size open, since the app reads them line by line and next to its usage scans. A session that takes more than 20 seconds to read, has over 500,000 replies, or has a compressed log that expands to over 512 MiB says that it is too long. The app doesn’t show a part of it as if it were the whole session.

Open **Session totals** for the selected date range and the all-dates token categories. Partial and missing usage messages stay visible above the replies. [Matched captures](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#windows-session-totals-disclosure)

![Archived Codex session showing its prompt groups and the expanded first reply.](assets/windows-final-codex-replies.jpg)

[Earlier window capture](assets/windows-session-details.jpg)

[Current list, compact window, and keyboard capture](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_SESSIONS_VISUAL.md)

Turns show input, output, and cache reads. Claude Code also shows cache writes when present. Codex reasoning is included in output. If the local JSONL transcript is missing or only partly available, the session summary still shows the totals reported by Tokscale. Turns, prompts and replies stay on this computer. Titles do too, unless I turn on [**Session titles**](WINDOWS_SAVED_HUBS.md#share-local-usage) for a Hub that allows them.

## Compare with Javis

I ran Javis v0.108.0 and the Rust build against the same synthetic Codex archive and live Claude Code logs. I also checked that Rust could find a Codex title saved only in its state database and pick up changes to saved titles while the session view was open.

| Fixture | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Archived Codex | 2 turns, 240 tokens | 2 turns, 240 tokens |
| Claude Code before append | 2 turns, 290 tokens | 2 turns, 290 tokens |
| Claude Code after live append | 3 turns, 355 tokens | 3 turns, 355 tokens |
| Codex after repeating the same usage record | 3 turns, 320 tokens | 2 turns, 240 tokens |

In the last case, the repeated record carries the same cumulative counters. The pinned Tokscale scanner still reports 240 tokens for that session. [Turn replay output](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_session_details_results.json)

```powershell
foreach ($engine in 'electron', 'rust') {
    uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_session_details.py $engine `
        --output "$env:TEMP\session-details-$engine.json"
    if ($LASTEXITCODE -ne 0) { throw "$engine session details replay failed" }
}
```

Javis v0.108.0 splits a session’s whole cost across the replies it shows, so the replies of a Claude Code session that started subagents also carry the subagents’ cost. Rust keeps that part on its own line.

## Large Windows replay

I repeated the 3,160-session benchmark on Windows 11 build 26300 with the pinned Tokscale scanner. Both apps completed eight fresh starts, eight starts with saved profiles, and sixteen live updates. All Today totals matched the fixture. The Rust run also checked Yesterday, This Month, and Last 30 Days. Sessions stayed closed during this replay.

| Median | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today | 4.84 s | 3.37 s |
| Existing profile to Today | 1.99 s | 0.21 s |
| New turn to Today | 2.75 s | 1.98 s |
| Private memory, open | 744 MiB | 121 MiB |
| Private memory, hidden | 617 MiB | 123 MiB |

Open memory includes child processes with the Javis dashboard or Rust Home visible. The slowest update took 2.82 s on Javis and 2.14 s on Rust. Javis used 0.94 and 0.94 CPU-seconds per minute in the two 20-second hidden samples. Rust used 7.39 and 6.83. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_session_details_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_session_details_rust_results.json) · [Replay setup](../benchmarks/README.md#repeat-the-replay)
