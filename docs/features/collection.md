# Usage collection

[All features](../README.md#what-gets-counted) · **Where:** Settings → Collection · **Systems:** Windows, macOS, Linux

## Summary

The app counts tokens from the logs that coding tools leave on this computer. A bundled scanner reads them, and the app keeps the totals up to date while you work. Collection settings decide which tools are counted, how often they are read and what is kept.

## Details

### Where the numbers come from

The app runs the Tokscale scanner, which ships beside it, on each tool's local folders and databases. Usage scans run offline. Codex and Claude Code folders are always included. The other tools are looked for in their usual places, which you can see in each tool's details.

Some sources are not plain log files and have their own switches: [Cursor](cursor.md), [Antigravity](antigravity.md), [ChatGPT and Codex cloud tasks](chatgpt-tasks.md), [WSL](wsl.md) and Amp (which can ask Amp's own program for the account's threads once an hour).

### Supported tools

Codex, Claude, OpenCode, Hermes Agent, Goose, Cursor, GitHub Copilot, Cline, Kilo, Zed, Kiro, Antigravity, Gemini CLI, Amp, Factory Droid, Kimi, Qwen, Grok Build, Pi, Oh My Pi, OmO Native, OpenClaw, Cherry Studio, LM Studio, Xiaomi MiMo, Muse Code, Unsloth, CodeBuddy, WorkBuddy, Qoder, Qoder CN, Proma, CatPaw, ZCode, Command Code, Reasonix, DeepSeek Harness, Devin, fx, MiniMax Code, Mistral Vibe, Prime Agent, Jcode, Junie, OpenCodeReview, Raven and Augment Code.

Every tool is tracked from the start except CatPaw.

### The tool list

**Track** decides whether a tool is collected at all. **Show** decides whether it appears in the main Tools list. You can search, pin a tool to the top and drag rows to reorder them. At least one tool stays tracked.

| Label | Meaning |
| --- | --- |
| Tracked | Collected, and it has usage |
| Waiting for data | Tracked, nothing counted yet |
| Not installed | Tracked, but its folder was not found |
| Needs review | Some records could not be read and are not counted |
| Needs attention | The app fetches this tool's usage and the last try failed |
| Has data, Detected | Not tracked, but usage or a folder exists |

Opening a tool shows its source folders, its Today, This month and All time counts, and **Re-scan this tool**.

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Collection frequency | Live watch, Smart (10 minutes), Every 5, 15 or 30 minutes | Live watch |
| Trend scan interval | 5, 10, 15, 30 or 60 minutes | 15 |
| Preserve deleted session usage | On, off | On |
| Scan tools inside WSL (Windows) | On, off | Off |
| Extra source folder | A full folder path, per tool | None |

**Live watch** collects when watched usage files change, and also checks every five minutes. **Smart** checks every ten minutes and skips the scan if the watched files reported no changes. The timed choices scan on their interval instead of watching files. **Refresh** works in every mode. **Full scan** reads everything again, which helps after you import or correct older records. The trend interval paces the daily history behind This Month and the trend views.

### Extra folders

You can add a folder for any tool except Goose, up to 16 per tool and 64 in all. A folder and its children count once. The app also reads extra folders from your own Tokscale `settings.json` and rates from its `custom-pricing.json`, without changing those files.

### Errors and what is saved

A record the scanner cannot read is left out on its own, and the tool says **Needs review**. If a scan fails, the app shows the error and tries again after a short wait. The settings are saved as you change them, in `collection.json` and `tool-list.json` in the app's data folder. Usage stays on this computer unless you turn on Hub sharing, see [Shared data](shared-data.md).

## How it works

```mermaid
flowchart LR
    Logs["Tool logs and databases"] --> Watch["File watches and timers"]
    Settings["Collection settings"] --> Config["usage Config"]
    Config --> Worker["Collector worker"]
    Watch --> Worker
    Worker --> Scanner["Tokscale scanner<br/>offline JSON reports"]
    Scanner --> Parse["scanner_report parsing"]
    Parse --> Store["History store"]
    Parse --> UI["Views"]
```

1. `Settings::collector_config` in `collection_settings.rs` turns the saved profile into a `Config`.
2. `Collector::start` runs one worker thread. `source_paths::watch_roots` lists what to watch, and `watch_fallback` polls database sources that native notifications can miss.
3. Changes are debounced before a Today scan. Smart mode only notes activity and waits for its timer.
4. `report_command` starts the scanner with JSON output, and `scanner_report` reads the rows. Unreadable rows are left out and noted.
5. `today_retry` keeps the last verified numbers of a tool that times out, so the others still update.
6. Snapshots go to the [history](history.md) store and to the views.

### Code preview

From [`src/collection.rs`](../../src/collection.rs):

```rust
    pub fn interval(self) -> Duration {
        Duration::from_secs(match self {
            Self::Live | Self::Every5Minutes => 300,
            Self::Smart => 600,
            Self::Every15Minutes => 900,
            Self::Every30Minutes => 1800,
        })
    }

    pub fn watches_sources(self) -> bool {
        matches!(self, Self::Live | Self::Smart)
    }
```

This sets the timer of each frequency and says that only Live watch and Smart follow file changes.

From [`src/usage.rs`](../../src/usage.rs):

```rust
    let common = [
        "--offline",
        "--bucket-timezone",
        zone,
        "--json",
        "--group-by",
        group,
        "--no-spinner",
    ];
    let mut command = Command::new(&config.scanner);
```

Every usage report asks the scanner to work offline, in the local time zone, with JSON output.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/usage.rs`](../../src/usage.rs) | Worker thread, scans and scheduling | `Collector` |
| [`src/collection.rs`](../../src/collection.rs) | Frequencies and trend intervals | `Cadence` |
| [`src/usage/source_paths.rs`](../../src/usage/source_paths.rs) | Where each tool keeps its data | `watch_roots` |
| [`src/usage/watch_fallback.rs`](../../src/usage/watch_fallback.rs) | Polling for changes notifications miss | `NativeWals` |
| [`src/usage/today_retry.rs`](../../src/usage/today_retry.rs) | Keeps numbers of a tool that times out | `Retry` |
| [`src/usage/tokscale_inputs.rs`](../../src/usage/tokscale_inputs.rs) | Extra folders and prices from Tokscale files | `supports_folders` |
| [`src/scanner_report.rs`](../../src/scanner_report.rs) | Reads scanner reports and the tool list | `Tool` |
| [`src/windows/collection_settings.rs`](../../src/windows/collection_settings.rs) | The Collection page | `Settings` |
| [`src/windows/tool_list.rs`](../../src/windows/tool_list.rs) | Track, show, pin and order | `Found` |
| [`src/windows/installed_tools.rs`](../../src/windows/installed_tools.rs) | Finds which tools are present | `Finder` |

## Limits

- A tool that keeps no local log can only be counted if it has one of the special sources above.
- The support for many tools has been checked with generated test data, not with every real account or layout.
- Goose does not take extra folders.

## More

[History and date ranges](history.md), [Live rate](live-rate.md), [Model pricing](model-pricing.md), [WSL](wsl.md), [Cursor](cursor.md), [Antigravity](antigravity.md), [ChatGPT tasks](chatgpt-tasks.md). Test results: [collection](../WINDOWS_COLLECTION.md), [provider coverage](../PROVIDER_COVERAGE.md).
