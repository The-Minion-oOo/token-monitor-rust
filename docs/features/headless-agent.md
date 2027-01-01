# Headless agent

[All features](../README.md#phone-and-other-computers) · **Where:** command line, `token-monitor-agent` · **Systems:** Windows, macOS, Linux

## Summary

`token-monitor-agent` collects usage without a window and sends it to a Hub, runs a Hub, or does both, with a dashboard for the terminal. The first run in a terminal starts a setup, and nothing starts by itself at sign-in.

## Details

### Commands

| Command | What it does |
| --- | --- |
| `token-monitor-agent` | Starts the saved role, or setup the first time |
| `setup [--plain]` | Changes the setup. `--plain` asks for numbers, for screen readers. |
| `agent`, `hub`, `both` | Starts that role this time |
| `run [role]` | Starts with plain lines, as for a service |
| `status` or `doctor` | Checks setup, Tokscale and the Hub |
| `once` | Sends usage one time |
| `preview` | Prints what would be sent |
| `version`, `--version`, `-v` | Prints the version |
| `--help`, `-h` | Prints help |

### Direct options

When you give options, setup is ignored. The secret comes from `TOKEN_MONITOR_RUST_HUB_SECRET`.

| Option | What it does | Default |
| --- | --- | --- |
| `--hub <URL>` | Hub to send to | `http://127.0.0.1:17324` |
| `--scanner <path>` | Where Tokscale is | `tokscale` |
| `--state-dir <directory>` | Where the agent keeps its files | `agent-data` |
| `--clients <IDs>` | Tools to read, comma separated | `codex,claude` |
| `--name <name>` | Device name, up to 120 characters | `Token Monitor Agent` |
| `--interval <seconds>` | 1 to 1800 | 300 |
| `--system` | Send how busy the computer is (or `TOKEN_MONITOR_SYSTEM=1`) | Off |
| `--share-lifetime-history` | Also send older usage | Off |
| `--no-history` | Send totals without new dated history | History on |
| `--watch` | Scan soon after Codex and Claude Code logs change (desktop build) | Off |
| `--wsl` | Include running WSL distributions (Windows) | Off |
| `--projects` | Totals by project folder name (Windows) | Off |
| `--session-archive` | Keep usage of removed logs (Windows) | Off |
| `--once` | One scan and upload, then stop | Off |
| `--dry-run` | Scan and show, send nothing | Off |

`--no-history` and `--share-lifetime-history` can't be combined.

### Setup and roles

Roles are **Agent** (send to a Hub), **Hub** (collect from others) and **Both**. Setup asks for the language, role, Hub, device name, tools, limits and the Tokscale path. Nothing is saved until the last question. It is kept in `agent.json`. On Windows the saved secret is encrypted; on Linux and macOS it is plain text in a file only your user can read.

### Dashboard keys

| Key | What it does |
| --- | --- |
| ← → or 1 2 3 | Today, This Month, All Time |
| ↑ ↓ | Select a device in the Hub view |
| Tab | Switch between the Hub and this computer |
| b | Show or hide frames |
| c | Filled chart or a line |
| q or Ctrl+C | Quit |

Below 38 columns or 9 rows it asks for more room. `NO_COLOR` turns the colors off.

### What is sent

Totals, costs, tool and model breakdowns, daily history, device name, system, processor type and agent version. Limits go only if chosen in setup. No session titles, prompts or paths. See [Shared data](shared-data.md).

## How it works

```mermaid
flowchart LR
  A["Command line or agent.json"] --> B["Role"]
  B --> C["Scan with Tokscale"]
  C --> D["share loop"]
  D --> E["Upload to the Hub"]
  B --> F["Run a Hub"]
  E --> G["Dashboard or plain lines"]
  F --> G
```

1. `run` in `src/agent.rs` reads the command with `Command::parse`.
2. Saved settings come from `Settings` in `src/agent/settings.rs`.
3. `share` scans, sends, and waits for the next interval. A failed send is retried with growing pauses.
4. The Hub role uses the same server as the [standalone Hub](standalone-hub.md).
5. `Dashboard` in `src/agent/dashboard.rs` draws the views and handles keys.

### Code preview

From [`src/agent.rs`](../../src/agent.rs):

```rust
        let delay = match result {
            Ok(scan) => {
                report.note(Note::Shared(&scan.body))?;
                if once {
                    return Ok(());
                }
                retry = FIRST_RETRY;
                interval.saturating_sub(scan.at.elapsed()).max(retry)
            }
            Err(error) if once || error.kind() == io::ErrorKind::PermissionDenied => {
                return Err(error);
            }
```

This decides that a refused secret, or any error with `--once`, ends the agent instead of retrying.

From [`src/agent/dashboard.rs`](../../src/agent/dashboard.rs):

```rust
    fn press(&mut self, key: Key) -> bool {
        match key {
            Key::Char('q') | Key::Interrupt => return false,
            Key::Char('b') => self.look.framed = !self.look.framed,
            Key::Char('c') => self.look.outline = !self.look.outline,
            Key::Char(digit @ '1'..='3') => self.tab = digit as usize - '1' as usize,
            Key::Left => self.tab = (self.tab + 2) % 3,
            Key::Right => self.tab = (self.tab + 1) % 3,
            Key::Tab if self.agent.is_some() => self.hub_first = !self.hub_first,
```

These are the dashboard keys.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/agent.rs`](../../src/agent.rs) | Commands, options, collect and upload | `Options` |
| [`src/agent/settings.rs`](../../src/agent/settings.rs) | Saved setup | `Settings` |
| [`src/agent/dashboard.rs`](../../src/agent/dashboard.rs) | Terminal dashboard | `Dashboard` |
| [`src/bin/token-monitor-agent.rs`](../../src/bin/token-monitor-agent.rs) | Program entry | `main` |

## Limits

- It needs Tokscale installed, and reads only the machine it runs on. On WSL, run it inside the distribution that owns the logs.
- Limit checks are not in the small Linux server build. They need the `linux-desktop` feature.
- Nothing starts at sign-in. Give `token-monitor-agent run` to your service manager.
- I have not checked the dashboard in every terminal.

## More

- [Standalone Hub](standalone-hub.md)
- [Shared data](shared-data.md)
- [Connect to a Hub](connect-to-a-hub.md)
- [Headless agent notes](../HEADLESS_AGENT.md), with a service file example
