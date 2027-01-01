# Collection and retention on Windows

Open **Settings → Collection**. The list at the top chooses which tools are collected, shown and pinned. Tools without data on this computer are folded under **Not found**. They stay tracked. [Tool list](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#windows-collection-settings)

Every control saves as soon as it changes, and only the edited setting changes in the saved file. Under **Extra sources**, choose a tool, paste the full path to an extra log folder, and click **Add folder**. The menu lists the tools that support extra folders. Their default locations still count. A folder and its children count once, including when a link points to the same folder. Collection reads up to 16 extra folders per tool and 64 in all.

The app also reads extra folders from Tokscale’s `settings.json`, and reads hand-written rates from its `custom-pricing.json`. The app keeps these files as they are. Rates saved in **Models and pricing** take precedence for the same model. On Windows, logs from `tokscale headless` for Codex and mcode are collected too.

![Current Collection section and source controls.](assets/windows-settings-collection.jpg)

[Original test capture](assets/windows-collection.jpg)

**Live watch** picks up file changes and also checks every five minutes. **Smart** checks for activity at ten-minute intervals and skips scans when its file watches report no changes. Both watch the folders where Claude Desktop and cc-mirror keep their sessions, and the Antigravity and OpenCode sessions that Orca and T3 Code start. `COPILOT_HOME`, `ORCA_USER_DATA_PATH` and `T3CODE_HOME` can name other folders. Choose **Every 5, 15, or 30 minutes** for timed collection. **Refresh** still works in every mode.

**Trend scan interval** sets how often the daily history behind This Month and the trend views is scanned again. It can be 5, 10, 15, 30, or 60 minutes and starts at 15. Today still follows the collection frequency.

**Start scan** under **Full scan** reads Today, the daily history, This Month, and All Time again. The button stays off until every report is in, then the line below it says whether the scan finished.

If a record in a scanner report can’t be read, or one of its numbers can’t be right, the app leaves out only that record. The tool then says **Needs review** in the list, and its details say that some records aren’t counted. That stays until a later scan can read them all or collection starts again. If the record doesn’t name a tracked tool, the same note stands under **Full scan**. An incomplete history scan keeps the last saved history.

**Preserve deleted session usage** is on by default. The active archive keeps up to 400 calendar days of observed usage. The app also keeps what each session used, with its models, projects and costs, so Today, This Month and All Time stay whole when a tool deletes its logs or you stop tracking it. [Usage of deleted logs](WINDOWS_HISTORY.md#usage-of-deleted-logs) Turning the switch off skips both, so every total uses counts from the available logs. The existing archive stays on disk and is available again when the switch is turned back on. After the Sessions view has loaded, Collection also shows how many sessions exist only in the archive. Each set of source folders and time zone has its own archive. Switching folders leaves the previous set’s archive available if you switch back.

**Clear retained data** asks for confirmation, stops collection, deletes the saved days and sessions for every set of folders and time zone and the saved links from worktrees to their projects, and starts collection again. Settings, source logs, renamed copies of damaged days, and any other files in those folders stay in place. If a file can’t be deleted, the app still deletes the rest and says that some data may already be gone. Usage still in the logs comes back with the next scan.

**Cursor usage** chooses between export files on this computer and a sync with Cursor, which is off by default. Only one of them counts. [Cursor usage](WINDOWS_CURSOR_EXPORTS.md)

**Scan tools inside WSL** reads the running WSL distributions and is off by default. The app reads session titles from its copies of OpenCode, Zcode and Devin databases while the source distribution is running. If two databases give a session different titles, neither title is chosen. A folder inside WSL is only opened while its distribution is running.

If the saved settings can’t be read when the app starts, Collection uses the defaults and leaves the file alone. The next change tries the file again. If it opens, the app loads your saved settings and asks you to make the change again. If its contents are damaged, the app keeps it beside the new file as `collection.unreadable-1.json`. AI Tool Limits and the export schedule work the same way.

## Tasks from ChatGPT

ChatGPT can run tasks of its Chat and Work tabs on this computer. Codex keeps no log of them, so I can only count what OpenAI’s server reports while a task runs. **Collect local Codex Work usage** turns that on. It is experimental and starts off, and it needs Codex to be tracked and signed in with ChatGPT.

- **What is sent where.** While ChatGPT has a process here that can run tasks, the app connects to `codex-cloud-backend.chatgpt.com` with the sign-in in Codex’s `auth.json`, through the proxy of the app. It lists these tasks every five seconds while one runs and every 30 seconds otherwise, and subscribes to the running ones. If the server refuses the sign-in, the app sends nothing more until Codex’s `auth.json` changes. After other errors it waits longer each time, up to ten minutes. It reads names, models, folders, states and token counts, and it never sends a prompt, a file, an approval or your usage. The sign-in is only read, never renewed or saved again.
- **What counts.** A task counts only when the server says it runs in the environment of a `codex exec-server` process on this computer. Tasks in the cloud or on another computer stay out.
- **What can be missing.** The first reading after each connection only sets the starting point, because the server can repeat an old one. A task with a single reading, or one that ran while the app was closed, isn’t counted and can’t be recovered.
- **No session twice.** Each task becomes a small log in the app’s own `usage\codex-work` folder, which the scanner reads like a Codex session. It holds token counts, the model, the folder and the task’s name. Once Codex writes a log for the same task, that log counts alone, also on the days that are already saved.

**Collect Codex cloud usage** does the same for cloud tasks of Codex that you start in ChatGPT’s app on this computer. It has its own switch and starts off too. The server lists the cloud tasks of your whole account, so the app looks in ChatGPT’s saved state, `.codex-global-state.sqlite` in the Codex folder, to see which of them were started here. That file is only read, and what it holds is sent nowhere. Each cloud task then counts on one computer. As soon as that file names a task, the app stays connected to the same server, also while nothing runs. A cloud task keeps the name of its folder in the cloud as its project, and nothing is looked up at that path on this computer.

**Show local Codex Work and cloud task usage** takes the recorded tasks out of every total without deleting them. Turning it back on brings them back.

## Compare with Javis

I ran the packaged Javis v0.108.0 build and the Rust build with the same generated Codex and Claude Code logs. Even with the same Codex folder listed twice and its child folder listed separately, both apps counted each turn once. In the five-minute mode, a new turn stayed pending through a five-second observation and appeared after a manual refresh. Javis’s **Collect trend data** setting stayed on during the retention checks.

| Check | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Today with default sources | 350 tokens | 350 tokens |
| Today with the extra and overlapping folders | 700 tokens | 700 tokens |
| Today after a new turn and manual refresh | 840 tokens | 840 tokens |
| Yesterday’s calendar count after log deletion and restart, preservation on | 210 tokens | 210 tokens |
| Yesterday’s calendar count after restart, preservation off | 210 tokens | 0 tokens |
| Today after removing the extra folders | 350 tokens | 350 tokens |

I removed the extra Codex folder from Windows Settings with the Rust app open. The Hub went from 700 to 560 tokens and used the new 15-minute schedule for freshness. [Javis collection settings](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/configuration.md) · [Collection replay output](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_collection_results.json)

```powershell
foreach ($engine in 'electron', 'rust') {
    uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_collection.py $engine `
        --output "$env:TEMP\windows-collection-$engine.json"
    if ($LASTEXITCODE -ne 0) { throw "$engine collection replay failed" }
}
```

Run the same replay with `rust --smart` to check the ten-minute timer and the Hub’s freshness window.

## Large Windows replay

I repeated the 3,160-session fixture on Windows 11 build 26300 with the pinned Tokscale scanner and default collection settings. Both apps completed eight fresh launches, eight launches with saved profiles, and sixteen live updates. The Today totals matched on every update. Rust also checked Yesterday, This Month, and Last 30 Days.

| Median | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today | 4.48 s | 3.36 s |
| Existing profile to Today | 1.72 s | 0.23 s |
| New turn to Today | 2.63 s | 1.94 s |
| Private memory, open | 748 MiB | 122 MiB |
| Private memory, hidden | 597 MiB | 123 MiB |

Open memory includes the whole app process tree with the Javis dashboard or Rust Home visible. The slowest live update took 3.226 s on Javis and 2.016 s on Rust. In the two 20-second hidden samples, Javis used 1.127 and 1.177 CPU-seconds per minute and Rust used 6.116 and 6.955. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_collection_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_collection_rust_results.json) · [Replay setup](../benchmarks/README.md#repeat-the-replay)
