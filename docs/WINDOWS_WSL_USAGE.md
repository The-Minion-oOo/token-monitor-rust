# WSL usage on Windows

Open **Settings → Collection** and turn on **Collect usage from running WSL distributions**. The setting starts off. Collection checks the running distribution list and looks for supported log paths in `/root` and under `/home`. It includes those paths in the same scan as the Windows files. Docker’s internal distributions are excluded. [WSL file access](https://learn.microsoft.com/en-us/windows/dev-environment/wsl-interop) · [Supported file paths](../src/usage/wsl.rs)

## Hermes SQLite export

The Windows scanner reads a closed Hermes export from its local staging folder. Publish `state.db` under `~/.local/share/token-monitor-rust/sqlite-export/hermes` inside the distribution. Export to a temporary file in that folder and move it into place after SQLite closes it. Run these commands in the WSL home that owns the Hermes database, with the SQLite CLI installed.

```sh
(
  set -eu
  dir="$HOME/.local/share/token-monitor-rust/sqlite-export/hermes"
  mkdir -p "$dir"
  cd "$dir"
  tmp=$(mktemp ./.publish.XXXXXX)
  trap 'rm -f -- "$tmp"' EXIT
  sqlite3 -readonly "$HOME/.hermes/state.db" ".backup '$tmp'"
  test "$(sqlite3 "$tmp" 'PRAGMA journal_mode=DELETE;')" = delete
  mv -f -- "$tmp" ./state.db
)
```

Rust accepts closed exports up to 128 MiB. It copies an export again only after the file changes or you select **Refresh**, and does the same for MiniMax Code sessions. Staged files are removed on a normal exit. After a crash, the next run with WSL collection on removes the copies that were left behind. Other live SQLite databases will need separate checks. Javis documents a Linux headless agent for SQLite collection in WSL. [Javis’s WSL SQLite guide](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/wsl-sqlite-setup.md)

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

Javis v0.109.0 recognized the Hermes marker. The first scanner call reached the 15-second limit. A repeat with a 45-second limit completed with zero adapter failures and returned no Hermes usage. The reason for the missing usage remains open. Both disposable runs restored the original distribution inventory after cleanup. [Replay with `--hermes-database`](../benchmarks/windows_wsl_usage.py) · [Javis WSL adapter](https://github.com/Javis603/token-monitor/blob/v0.109.0/src/shared/wslUsage.js)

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

I ran six more generated sources under a regular WSL home. Rust and Javis v0.108.0 agreed on Gemini CLI (37), Droid (135), Jcode (38) and Junie (37), and on Grok Build with either log format (125 each, 250 together). The unified log also works in Rust when no legacy sessions folder exists. Rust counted 10,300 Qwen Code tokens, including 120 reasoning tokens. The reference counted 10,180. More file layouts and databases remain open. [Issue #110](https://github.com/The-Minion-oOo/token-monitor-rust/issues/110)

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

Run the WSL fixture with `--minimax`, a fresh disposable WSL2 distribution receipt, the Preview 5 scanner, and the Javis v0.109.0 source. Database-backed attribution and other file layouts remain open. [Fixture runner](../benchmarks/windows_wsl_usage.py) · [Pinned Tokscale MiniMax reader](https://github.com/Javis603/tokscale/blob/f939029b4bc8f48412127890c1b9297b83024a26/crates/tokscale-core/src/token_monitor/mcode.rs) · [Issue #110](https://github.com/The-Minion-oOo/token-monitor-rust/issues/110)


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
