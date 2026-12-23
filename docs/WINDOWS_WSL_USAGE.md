# WSL usage on Windows

Open **Settings → Collection → Sources and export** and turn on **Scan tools inside WSL**. The setting starts off. Collection checks the running distribution list and looks for supported log paths in `/root` and under `/home`. It includes those paths in the same scan as the Windows files. Docker’s internal distributions are excluded. [WSL file access](https://learn.microsoft.com/en-us/windows/dev-environment/wsl-interop) · [Supported file paths](../src/usage/wsl.rs)

## Databases and other home-only files

Some tools keep usage in SQLite or in a folder the scanner only looks for inside a home directory. For those, I copy the files from the running distribution to a local staging folder and scan the copy. The original database is only read, and SQLite never opens it over the network path, so it can't leave a lock or shared-memory file inside the distribution.

| Tool | Copied from the Linux home |
| --- | --- |
| Amp | Sync cache in `.config/tokscale/amp-cache/threads`, and saved threads |
| Antigravity | Conversation databases for the CLI and the extension |
| Claude Desktop | Agent and Claude Code session transcripts, and the conversation cache |
| Cline | CLI sessions in `.cline/data/sessions` |
| Copilot | Desktop and CLI databases, CLI session state, telemetry and VS Code chats |
| Devin | CLI database and session logs, and desktop event logs |
| Goose | `sessions.db` in either data folder |
| Hermes | `state.db`, named profiles and the call log |
| Kilo | `kilo.db` |
| Kiro | CLI database, sessions and IDE storage |
| MiMo Code | `mimocode.db` and its channel databases |
| OpenClaw | Agent databases and transcripts |
| OpenCode | `opencode.db`, its channel databases and older message files |
| Unsloth | `studio.db` |
| WorkBuddy | `workbuddy.db` and project logs |
| ZCode | `db.sqlite` and project logs |
| Zed | `threads.db` |

A copy includes the database and its write-ahead log, so recent rows are counted before the tool checkpoints them. I copy the database first and the log second, then compare both with how they looked before. Rows added to the same log are fine, because SQLite ignores a partly copied transaction. If the database itself changed or the log started over, I copy again, up to three times. After that, or with an unfinished rollback journal, the last good copy stays in use until the next check. An empty, damaged or unreadable database is skipped.

- Copies are checked every five minutes, when the running distributions change, and when you select **Refresh**. If nothing changed, nothing is copied and the last scanner report is used again.
- Each Linux home can use up to 1 GiB of copies, and each tool up to 65,536 files and folders. A tool that doesn't fit is left out, and Home names it: **Too large to copy from WSL, so not counted**. Claude is copied last.
- Claude Code's logs are read in place unless Claude Desktop has sessions too, or OpenCode ran some of them. The scanner drops those repeats only when it reads both tools together. If Claude doesn't fit beside OpenCode, I leave OpenCode out, so a session never counts twice.
- If the scanner can't read a copy, the last report from the same day stays in use. Without one, Home shows **Could not read some WSL usage, so totals may be low.** A scan that failed slowly is tried again after five minutes or on **Refresh**.
- The app checks that a distribution is running before each home and tool, before each database copy and after a read error. It stops with that distribution as soon as it isn't running.
- The copies can hold conversation text, because a database is copied whole. They stay in the app's cache folder in two folders per Linux home, which take turns. They are removed on a normal exit or when the distribution stops. After a crash, the next start removes them, even with WSL collection off.
- Active time still comes from the main scan, so a copied source adds tokens and cost only.

When a distribution stops, its copies are removed and live totals drop to what is still readable. Recorded daily history stays. When it starts again, the next scan brings its usage back.

### Hermes export

An export published under `~/.local/share/token-monitor-rust/sqlite-export/hermes/state.db` still works. It is read only when `~/.hermes/state.db` isn't there, for example with a custom Hermes folder. A live database that is busy or damaged doesn't bring the older export back.

### Detected distributions and tools

The data for Javis's **WSL detection** panel is ready, but the settings page doesn't show it yet. It lists every distribution, marks stopped ones with **The WSL distribution is stopped.**, and reports each tool found in the running ones with or without usage. Stopped distributions are listed by name and never opened. It uses the copies that collection already made, so it has nothing to show before the first scan. [Detection](../src/usage/wsl/detection.rs)

### Comparison with the pinned scanner

I generated one Linux home with the tools above and kept each SQLite write in an open write-ahead log. Javis runs the pinned scanner directly on the Linux home, so I ran it the same way on the same files. Every client, session, model, token and cost row matched for all time and for today, and so did daily graph totals. Collection left the generated home unchanged.

| Source | Tokens | Source | Tokens |
| --- | ---: | --- | ---: |
| Amp | 570 | Kilo CLI | 158 |
| Antigravity CLI | 16,840 | Kilo extension | 128 |
| Antigravity extension | 6,330 | Kiro | 104 |
| Claude, with Desktop | 90 | MiMo CLI | 87 |
| Cline | 196 | MiMo desktop | 30 |
| CodeBuddy | 137 | OpenClaw | 40 |
| Copilot | 416 | OpenCode | 401 |
| Devin CLI | 86 | Unsloth | 182 |
| Devin desktop | 68 | WorkBuddy | 68 |
| Goose | 1,700 | ZCode | 69 |
| Hermes | 2,370 | Zed | 63 |

A Claude Code session that OpenCode had run counted once, under OpenCode. For Amp's sync cache, the reference had a second copy under `AppData/Roaming`. On Windows the scanner looks there even for a Linux home, so it misses the cache at its Linux path.

This check uses generated folders in place of a network path. I haven't yet repeated it with live databases in a WSL2 distribution. [Fixture and comparison](../benchmarks/windows_wsl_sources.py)

```powershell
python benchmarks/windows_wsl_sources.py --scanner <path to the pinned tokscale.exe>
```

The scanner also looks in app-data folders and tool variables, so the comparison runs in an environment built from empty, where every home, app-data and temporary folder is a generated one. The test refuses to run otherwise.

### Refresh cost

I timed a refresh with nothing changed on a generated Linux home of 54 MB in 2,089 files. It holds the sources above, 50,000 more OpenCode messages and 2,000 more ZCode logs. Both are release builds, with the pinned scanner and a local folder in place of the network path. The time is the median of 11 refreshes. The bytes cover the app and the scanner together.

| Refresh with nothing changed | Before | Now |
| --- | ---: | ---: |
| Time | 3,782 ms | 245 ms |
| Read from disk or cache | 8.09 MB | 0.04 MB |
| Scanner runs | 2 | 1 |

"Before" is the first version that copied databases. The scanner now runs only for the Windows files and the logs read in place. Adding 5,000 copied rows to 5,000 different ones took 5,032 ms before and takes 14 ms now, as the median of seven runs. Other builds were running on the computer, so the times are rough.

## Earlier WSL2 checks

These results are from builds that read only a published Hermes export.

### Closed Hermes database after restart

I put identical generated database copies in the standard Hermes location and the Rust export location in a disposable Alpine 3.22.8 WSL2 distribution. The local Windows scanner control read 1,650 Hermes tokens from the same database.

```mermaid
flowchart LR
    Export["Closed Hermes database"] --> Stage["Local scanner copy"]
    Stage --> Running["WSL running · 1,650 Hermes tokens"]
    Running --> Stopped["WSL stopped · Windows usage only"]
    Stopped --> Running
```

| Rust collection state | Hermes tokens | Today tokens |
| --- | ---: | ---: |
| WSL collection off | 0 | 350 |
| WSL collection on | 1,650 | 2,000 |
| Distribution stopped and refreshed | 0 | 350 |
| Fixture distribution restarted | 1,650 | 2,000 |

Javis v0.109.0 recognized the Hermes marker. The first scanner call reached the 15-second limit. A repeat with a 45-second limit completed with zero adapter failures and returned no Hermes usage. I haven't found the reason. Both disposable runs restored the original distribution inventory after cleanup. [Replay with `--hermes-database`](../benchmarks/windows_wsl_usage.py) · [Javis WSL adapter](https://github.com/Javis603/token-monitor/blob/v0.109.0/src/shared/wslUsage.js)

## WSL2 replay

I used generated logs and a generated Hermes database in a disposable Alpine 3.22.8 distribution on Windows build 26300. The reference side ran Javis v0.108.0’s WSL collection adapter and the same pinned Tokscale executable with the fixture paths.

| Check | Observed result |
| --- | ---: |
| Rust, WSL collection off | 350 Today tokens |
| Rust, WSL collection on | 630 Today tokens |
| Javis, Windows and WSL scans added | 980 Today tokens |
| Rust, WSL-only prior day | 140 history tokens |
| Rust, closed Hermes export | 1,650 Hermes tokens, 2,280 Today tokens overall |
| Rust, additional WSL turn after refresh | 2,420 Today tokens overall |

Both homes held the same 350-token pair of files. The WSL home added 280 new Today tokens. A fresh Windows start with collection enabled left the stopped distribution stopped and reported 350 Windows tokens. The initial replay saw a running result after termination. It did not record a confirmed stop before that result, so it could not establish that the distribution restarted. [Issue #110](https://github.com/The-Minion-oOo/token-monitor-rust/issues/110) · [Fixture runner](../benchmarks/windows_wsl_usage.py) · [Raw WSL results](../benchmarks/windows_wsl_usage_results.json) · [Javis WSL collector](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/wslUsage.js)

### Reopening a cached session

I repeated the check with the same Windows process and the same session index. The live session showed three turns totaling 420 tokens. After the test distribution stopped, reopening the cached session showed **The WSL distribution is stopped.** The fixture stayed stopped through the reopen, refresh and exit. Refresh reported the 350 Windows tokens again. A sleep-only control and a separate file-read control also stayed stopped. [Fixture runner](../benchmarks/windows_wsl_usage.py)

I ran six more generated sources under a regular WSL home. Rust and Javis v0.108.0 agreed on Gemini CLI (37), Droid (135), Jcode (38) and Junie (37), and on Grok Build with either log format (125 each, 250 together). The unified log also works in Rust when no legacy sessions folder exists. Rust counted 10,300 Qwen Code tokens, including 120 reasoning tokens. The reference counted 10,180. [Issue #110](https://github.com/The-Minion-oOo/token-monitor-rust/issues/110)

### Workspace and CLI sources

I also checked Amp thread files, Copilot CLI telemetry, Kilo extension tasks from both VS Code locations, and Senpi child sessions at the home and project level. The Senpi test included an unrelated file beside the project’s task directory and kept it out of the totals. Live databases, Amp’s sync cache and VS Code Copilot chats need separate collection checks. [Fixture runner](../benchmarks/windows_wsl_usage.py)

### MiniMax Code stores

I ran a named Mavis profile in a disposable Alpine 3.22.8 WSL2 distribution on Windows build 26300. The snapshot and active log contain the same generated assistant reply. Rust staged the usage fields and counted that reply once. The source contains 40 input, 12 output, 6 cache read, 2 cache write, and 3 reasoning tokens. Transcript text, titles, workspace paths, and the runtime database stayed in the source profile.

| Check | Result |
| --- | ---: |
| Rust with WSL collection off | 350 Today tokens from Windows |
| Rust with WSL collection on | 413 Today tokens, including 63 from MiniMax Code |
| Rust after stopping WSL and refreshing | 350 Today tokens, WSL stayed stopped |
| Rust after starting WSL and reopening the app | 413 Today tokens |
| Javis v0.109.0 WSL adapter with the same scanner | 60 MiniMax Code tokens |

The Javis adapter gave the same 60-token result with its bundled scanner. Both scanners expose the three reasoning tokens separately. Rust includes them in the total. I also checked the scanner directly. It found the generated reply with the profile root and returned zero rows when passed the nested sessions directory.

Run the WSL fixture with `--minimax`, a fresh disposable WSL2 distribution receipt, the Preview 5 scanner, and the Javis v0.109.0 source. [Fixture runner](../benchmarks/windows_wsl_usage.py) · [Pinned Tokscale MiniMax reader](https://github.com/Javis603/tokscale/blob/f939029b4bc8f48412127890c1b9297b83024a26/crates/tokscale-core/src/token_monitor/mcode.rs) · [Issue #110](https://github.com/The-Minion-oOo/token-monitor-rust/issues/110)


## Windows usage regression

I reran the 3,160-log Codex and Claude Code workload with WSL collection off on release build `047d9d062b98068a1e3180653885208c6d6a9c1a`. Both sets of raw results record the same Rust executable and Tokscale hashes.

| Measurement | Result | Samples |
| --- | ---: | --- |
| Cold usage ready | 3,474.5 ms median | 2 starts |
| Warm usage ready | 224.5 ms median | 2 starts |
| Live usage update | 1,943.5 ms median | 4 edits |
| Dashboard private memory | 139.2 MiB | 5-second interval |
| Hidden private memory | 140.5 MiB | 5-second interval |
| Hidden CPU | 20.8 CPU seconds per minute | 5-second interval, extrapolated |

[Raw Windows benchmark](../benchmarks/windows_wsl_legacy_rust_results.json) · [Benchmark runner](../benchmarks/windows_baseline.py) · [Earlier matched Windows comparison](WINDOWS_DATABASE_SOURCES.md)
