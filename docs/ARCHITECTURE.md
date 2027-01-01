# How the app is built

Token Monitor Rust reads the logs that AI coding tools leave on the computer, adds them up and shows the result. This page shows the parts and how data moves between them. For a single feature, open its page in [All features](README.md).

## Summary

- One Rust library (`src/lib.rs`) is behind three programs: the desktop app, the Hub for a server and the agent for a server.
- A separate program, Tokscale, scans most tool logs. The app starts it, reads its answer and adds what Tokscale doesn’t cover.
- A background thread collects. The window only draws what it last received, so a slow scan doesn’t block it.
- Everything is saved in one folder of your user account. Nothing goes to another device until you set up a Hub, iCloud sync or Discord.

## The whole picture

```mermaid
flowchart LR
    Logs["Logs and databases<br>of the AI tools"] --> Scanner["Tokscale scanner"]
    Logs --> Own["Own readers<br>src/transcripts"]
    Scanner --> Collector["Collector<br>src/usage.rs"]
    Own --> Collector
    Collector <--> Saved["Saved history<br>src/history.rs"]
    Collector --> App["Desktop app<br>src/windows.rs"]
    Providers["Provider websites<br>and local sign-ins"] --> Checks["Limit checks<br>src/windows/limit_checks.rs"]
    Checks --> App
    App --> Surfaces["Main window, Dashboard,<br>Edge Dock, bubble, tray"]
    App <--> Hub["Hub<br>src/hub.rs"]
    Hub <--> Others["Phone and<br>other computers"]
```

## The three programs

| Program | Starts in | What it does |
| --- | --- | --- |
| `token-monitor-rust` | [`src/main.rs`](../src/main.rs) → `run_desktop` | The desktop app, with its own Hub if you turn it on |
| `token-monitor-hub` | [`src/bin/token-monitor-hub.rs`](../src/bin/token-monitor-hub.rs) → `run_hub` | Only the Hub. [Standalone Hub](features/standalone-hub.md) |
| `token-monitor-agent` | [`src/bin/token-monitor-agent.rs`](../src/bin/token-monitor-agent.rs) → `run_agent` | Collects without a window. [Headless agent](features/headless-agent.md) |

## From a new reply to the screen

```mermaid
sequenceDiagram
    participant Tool as "AI tool"
    participant Worker as "Collector thread"
    participant Scan as "Tokscale"
    participant Window as "TrayApp"
    participant Hub as "Hub"
    Tool->>Worker: writes to its log
    Worker->>Scan: asks for today
    Scan-->>Worker: usage as JSON
    Worker->>Window: Update::Data, then wakes it
    Window->>Window: logic takes the update, ui draws it
    Window->>Hub: new snapshot, if sharing is on
```

1. `Collector::start` in [`src/usage.rs`](../src/usage.rs) starts a worker thread. It watches the folders of the tools and also scans at the chosen interval.
2. A change or a **Refresh** becomes a `Request`. `report_command` starts Tokscale with `--offline`, so a scan uses only local files.
3. The worker sends each result as an `Update` and calls `wake`, which asks the window for a new frame.
4. `TrayApp` in [`src/windows.rs`](../src/windows.rs) takes the updates in `logic` and draws in `ui`. The Edge Dock, bubble and tray get their numbers from the same state.
5. When a Hub is in use, the same snapshot goes there. Connected devices receive it over a stream that stays open.

## Source folders

| Folder or file | What is in it | Feature pages |
| --- | --- | --- |
| [`src/windows.rs`](../src/windows.rs), [`src/windows/`](../src/windows) | The desktop app on all systems: pages, settings, surfaces and limit checks. The name is from the time when only Windows had it | [Home](features/home.md) · [Dashboard](features/dashboard.md) |
| [`src/windows/unix/`](../src/windows/unix), [`src/windows/mac/`](../src/windows/mac) | What only macOS and Linux need | [Main window](features/main-window.md) · [Notch](features/notch-and-widgets.md) |
| [`src/usage.rs`](../src/usage.rs), [`src/usage/`](../src/usage) | The collector, WSL, Codex Work and saved sessions | [Collection](features/collection.md) · [WSL](features/wsl.md) |
| [`src/transcripts/`](../src/transcripts) | Readers for the logs of single tools | [Session details](features/session-details.md) |
| [`src/history.rs`](../src/history.rs), [`src/session_history.rs`](../src/session_history.rs) | Daily totals and sessions that stay after the logs are gone | [History](features/history.md) |
| [`src/hub.rs`](../src/hub.rs), [`src/hub/`](../src/hub), [`src/hub_wire.rs`](../src/hub_wire.rs) | The Hub, its routes and its data format | [Host a Hub](features/host-a-hub.md) |
| [`src/hub_client/`](../src/hub_client) | Sends to a Hub and reads from it | [Connect to a Hub](features/connect-to-a-hub.md) |
| [`src/agent/`](../src/agent) | The agent and its terminal dashboard | [Headless agent](features/headless-agent.md) |
| [`src/desktop_look/`](../src/desktop_look), [`src/desktop_locale/`](../src/desktop_locale) | Shared controls, icons, fonts and translations | [Appearance](features/appearance.md) · [Language](features/language.md) |
| [`src/desktop_plugins/`](../src/desktop_plugins) | The built-in plugins | [Plugins](features/plugins.md) |
| [`src/platform/`](../src/platform) | Processes, file identity and user folders on each system | [Collection](features/collection.md) |
| [`src/keyring.rs`](../src/keyring.rs), [`src/dpapi.rs`](../src/dpapi.rs) | Protects saved keys with the system | [Limit checks](features/limit-checks.md) |
| [`native/macos/`](../native/macos) | The macOS widgets, in Swift | [Notch and widgets](features/notch-and-widgets.md) |
| [`benchmarks/`](../benchmarks) | Test replays, their sample data and published measurements. Some run in the checks of each change | |
| [`scripts/`](../scripts) | Packaging and the check of the tool list | |

## Where data is saved

| System | Folder |
| --- | --- |
| Windows | `%LOCALAPPDATA%\TokenMonitorRust` |
| macOS | `~/Library/Application Support/Token Monitor Rust` |
| Linux | `~/.local/state/token-monitor-rust` |

Most settings are small JSON files there, one for each feature, such as `edge-dock.json` or `display-currency.json`. The desktop app encrypts saved keys with the protection of the system. [Limit checks](features/limit-checks.md) On macOS and Linux, the agent keeps its Hub secret as plain text in a file that only your user can read. [Headless agent](features/headless-agent.md)

## Network use

| Connection | When | Page |
| --- | --- | --- |
| Limit providers | For each provider you turned on | [Limit checks](features/limit-checks.md) |
| Your Hub | After you host one or connect to one | [Shared data](features/shared-data.md) |
| Price and currency lists | See the pages for the schedule | [Model pricing](features/model-pricing.md) · [Display currency](features/display-currency.md) |
| GitHub releases | After you turn on the update check | [Updates and support](features/updates-and-support.md) |
| Status pages, leaderboard, model scores, Discord | After you turn on or open the feature | [Provider status](features/provider-status.md) · [Leaderboard](features/leaderboard.md) · [Model Intelligence](features/model-intelligence.md) · [Discord](features/discord.md) |
