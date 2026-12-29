# Headless agent

`token-monitor-agent` runs without a window. It can send the usage of a computer to a Hub, be the Hub itself, or do both, and it has a dashboard for the terminal.

Run the agent on the machine that has the usage files. On WSL, run it inside the distribution that owns the logs and databases.

```sh
cargo build --release --locked --bin token-monitor-agent
```

Install the pinned Tokscale build for your platform. Put it on your path or pass its location with `--scanner`. The agent scans local usage with Tokscale in offline mode. [Pinned scanner release](https://github.com/Javis603/tokscale/releases/tag/token-monitor-8ec6738d)

## Set it up in a terminal

```sh
./target/release/token-monitor-agent setup
```

Setup asks for the language first and goes on in it. Then it asks what this computer does, which Hub it uses, the name of the device, the tools to read, whether to share limits and where Tokscale is. Enter alone keeps the value in brackets, and nothing is saved until the last question.

I choose the role, who can connect and the secret with ↑ and ↓, or with the number of a choice, and then Enter. `setup --plain` asks for the numbers line by line instead. Setup does that by itself in a terminal that is too small or can’t draw the choices, and on Windows while a screen reader runs. On Linux and macOS, use `--plain` with a screen reader.

I choose the role, who can connect and the secret with ↑ and ↓, or with the number of a choice, and then Enter. `setup --plain` asks for the numbers line by line instead. Setup does that by itself in a terminal that is too small or can’t draw the choices, and on Windows while a screen reader runs. On Linux and macOS, use `--plain` with a screen reader.

| Role | What it does |
| --- | --- |
| Agent | Sends the usage of this computer to a Hub |
| Hub | Collects the usage of other computers |
| Both | Runs the Hub and adds the usage of this computer to it |

The Hub listens on this computer only, unless I choose a private or Tailscale address. It always needs a secret. Setup never shows a saved one. It says only that there is one, and asks for it again when the address of the Hub changes. For a Hub on this computer, Enter creates a secret. If other devices need it, setup shows the new one once, so I can copy it. I can also type my own, and one with fewer than 16 characters needs a second confirmation. On Windows the saved secret is encrypted for the signed-in user. On Linux and macOS it is plain text in a file that only that user can read. `TOKEN_MONITOR_RUST_HUB_SECRET` replaces the saved secret while it is set.

| Command | What it does |
| --- | --- |
| `token-monitor-agent` | Starts the saved role, or setup the first time, with the dashboard in a terminal and plain lines elsewhere |
| `token-monitor-agent agent`, `hub` or `both` | Starts that role this time |
| `token-monitor-agent run` | Starts with plain lines, as for a service. A role can follow. |
| `token-monitor-agent setup` | Changes the setup. `--plain` asks for numbers, for example for a screen reader. |
| `token-monitor-agent status` | Checks the setup, Tokscale and the Hub, and names the tools with records that could not be read |
| `token-monitor-agent once` | Sends the usage one time, for the agent role |
| `token-monitor-agent preview` | Prints what would be sent |

The setup is in `agent.json`, in one of these folders:

- Windows: `%LOCALAPPDATA%\TokenMonitorRust\agent`
- Linux: `~/.local/state/token-monitor-rust/agent`
- macOS: `~/Library/Application Support/Token Monitor Rust/agent`

Set `"history": false` in `agent.json` to send period totals without new dated history. The direct command accepts `--no-history`. Set `"watch": true` or use `--watch` in a desktop build to scan sooner after changes to Codex and Claude Code session logs. The normal scan interval still applies to tools without a file watch. Set `"scanWsl": true` or use `--wsl` on Windows to include the available scanner folders in running WSL distributions. The watcher and WSL options start off. On Windows, `"projects": true` or `--projects` also lets the agent send Today, This Month and All Time totals by project folder name. Project sharing is off by default and sends neither folder paths nor session names. On Windows, `"sessionArchive": true` or `--session-archive` keeps usage from removed session logs in the agent’s own state. It is off by default. The archive stores usage rather than prompts or replies, and follows the selected tools.

If that file is damaged or has a role from a newer version, the agent says so and starts nothing. Setup then starts with what it can read, or from defaults, and keeps the old file as `agent.unreadable-1.json`. Setup names that copy at the end. It can hold the old secret as plain text, so delete it when you don’t need it. A language from a newer version falls back to the one of the system.

Nothing starts by itself when I sign in. To have that, I give `token-monitor-agent run` to the service manager of the system. On Linux, a user service in `~/.config/systemd/user/token-monitor-agent.service` can look like this. `systemctl --user enable --now token-monitor-agent` turns it on.

```ini
[Service]
ExecStart=%h/bin/token-monitor-agent run
Restart=on-failure

[Install]
WantedBy=default.target
```

With `run`, the agent and the Hub go on when nothing reads their output any more. `status`, `once` and `preview` end without an error then.

A service from before setup, which starts `token-monitor-agent` without arguments and with the secret in its environment, works as it did and ignores the saved setup. Add `run` to use what setup saved.

## Dashboard in the terminal

The dashboard shows the usage of this computer, with its trend, tools, models and latest sessions. A Hub shows its devices and the details of the selected one. With both roles, Tab switches between them.

| Key | What it does |
| --- | --- |
| ← → or 1 2 3 | Today, This Month or All Time |
| ↑ ↓ | Select a device |
| Tab | Switch between the Hub and this computer |
| b | Show or hide the frames |
| c | Filled chart or a line |
| q or Ctrl+C | Quit |

It is available in the seven languages of the app. Names in Chinese, Japanese and Korean keep the columns straight. In a small terminal it shows fewer parts, and below 38 columns it asks for more room. `NO_COLOR=1` turns the colors off. On a light background the colors get darker, if the terminal says what its background is. A console on Windows that doesn’t say what it is gets simpler characters.

New usage of Codex and Claude shows up within about 15 seconds, unless the interval is longer than five minutes. The screen is only drawn again when something on it changed. Names from logs and from a Hub are shown without their control characters. Session titles, folders and IDs are not shown at all.

Closing the terminal ends the dashboard and a Hub that runs in it. Use `run` as a service for one that stays. After quitting, Ctrl+C, a crash, or when the system ends it, the terminal is as it was before. If the process is killed, type `reset` on Linux or macOS, or open a new tab on Windows.

There is no dashboard when the output goes to a file or a pipe, in CI, or with `TERM=dumb`.

## Limits

Limits are off until I say yes to them in setup. Then I choose the tools by their IDs, and setup proposes those it finds on this computer. The agent asks each one the way the app does: Codex, Claude Code, Kiro, Antigravity, Grok, Muse, Volcengine and Alibaba Cloud through their own command, and the others with the sign-in or the API key that is already on this computer. That key or sign-in goes only to its own provider. [Codex](WINDOWS_CODEX_LIMITS.md) · [Claude Code](WINDOWS_CLAUDE_LIMITS.md) · [Tools](WINDOWS_TOOL_QUOTAS.md)

The agent has no accounts of its own. A key or a web session that I saved in the app stays in the app. For the same reason, there is one account for each tool.

After that, setup asks whether to share what was spent from balances too. That is off until I say yes, also for a setup saved in an earlier version. The agent sends only the spend that a provider itself reports, because it doesn’t add up the days.

They are checked as often as the app does it, and a restart or `once` from a scheduler doesn’t ask sooner. The first upload waits up to 30 seconds for the first answers. `preview` asks the tools too, because it prints what would be sent. When the agent ends, it also ends what it started.

The dashboard shows what is left of each limit and when it starts again, beside the activity. If they don’t all fit, those with the least left stay. It shows no balances and no accounts. In a terminal with 24 lines or fewer, the chart and the sessions can take the room.

The agent of Javis has limits on from the start. Mine asks first, because the check of a tool uses its sign-in. The options without setup never ask for limits.

The code for this comes with the desktop part, so the agent has it on Windows and macOS, and on Linux when it is built with `--features linux-desktop`. The small Linux build for servers has none, and its setup doesn’t ask.

## Prices

The agent downloads no prices. If the desktop app is on this computer, it copies the price lists that **Refresh prices** saved there under **Settings → Collection → Models and pricing**, and the rates you entered yourself, whenever the app has newer ones. If your rates are gone from the app, the agent removes its copy too. A `custom-pricing.json` that you wrote or changed in `tokscale` in the agent’s folder stays as it is. Without the app or its prices, a cost is only known where the log of the tool or Tokscale itself has it, and the rest is counted as tokens without a price. The agent of Javis downloads the lists every hour.

## Prices

The agent downloads no prices. If the desktop app is on this computer, it copies the price lists that **Refresh prices** saved there under **Settings → Collection → Models and pricing**, and the rates you entered yourself, whenever the app has newer ones. If your rates are gone from the app, the agent removes its copy too. A `custom-pricing.json` that you wrote or changed in `tokscale` in the agent’s folder stays as it is. Without the app or its prices, a cost is only known where the log of the tool or Tokscale itself has it, and the rest is counted as tokens without a price. The agent of Javis downloads the lists every hour.

## Without setup

Options work without anything saved, and nothing saved changes them. Set `TOKEN_MONITOR_RUST_HUB_SECRET` in the environment, then use the address and port of your Hub.

```sh
./target/release/token-monitor-agent --hub http://127.0.0.1:17324 --state-dir ./agent-data --name "Linux agent"
```

Run with `--once` for one upload or `--dry-run` to print a local report. The default interval is five minutes. The agent collects Codex and Claude Code by default. Use `--clients codex,claude,hermes` to include Hermes. List every tool you want in one agent.

If you select Cursor, put its usage exports in `tokscale/cursor-cache` under the agent state directory. A dry run reads a temporary copy of those exports.

## With the desktop app

The app and the agent read the same logs, so only one of them sends the usage of a computer to a Hub at a time. The agent stops with a message while the app sends to the same Hub or runs it, or while another agent sends to it. With both roles the Hub starts anyway, and its agent waits and sends as soon as the other program stops. The app and agents can send to different Hubs side by side. If the agent was first, the app still opens and shows its own usage. It says under **Settings → Multi-device Sync** that the agent is sending, and takes over as soon as the agent stops.

If the agent reaches the app’s own Hub through another name, such as a proxy, neither can tell that it is the same Hub, and both send. The Hub still counts this computer once. It uses what the agent sends and leaves out the app’s usage. Once the agent has sent nothing for 10 minutes, or for twice its interval if that is longer, the app’s usage counts again.

Both use one device ID, kept in the app’s folder for your user. The usage and the days of one replace those of the other on the Hub, also after you switch. If only one of them tracks a tool, the Rust Hub keeps the totals and the days of that tool while the other one sends. A Hub of the original app keeps the totals but not the days. The app can know more old days, because it keeps the totals of logs that a tool has deleted. An agent from before this keeps its ID, unless the app already has its own. In that case, it changes to the app’s ID and removes its old device from the Hub it sent to, after the next upload there.

If you choose another **Device ID** in the Windows app, the agent takes it over at its next start and removes the earlier device from its Hub.

An agent inside WSL has its own user folder and can’t see the app. Leave out WSL sources in the app when that agent sends them.

## What is sent

The agent sends Today, This Month and All Time usage, estimated cost where the scanner can verify it, and breakdowns by tool and model. It also sends the totals and costs of each day by tool, for up to 370 days, so a Hub has its charts when only agents report. The last 30 days are split into the kinds of tokens. If the scanner can’t read the days, the Hub keeps the ones it has. If a Hub refuses an update as too large, the agent sends it again with fewer days or none, and keeps to that size until it is restarted. The app does the same. The name of the device, its operating system with the version, its processor type and the version of the agent go along, and the dashboard shows them under the device. If limits are on, their percentages, amounts, reset times and the name of the plan go along, with a key made from the account that says nothing about it. The name or the email of an account doesn’t, as in the app. Session titles, prompts, transcripts and file paths stay local. When a Hub is offline, the agent keeps its last scan and retries the upload. It scans again once the interval has passed or a new day starts. Days follow the system time zone. On Linux and macOS, `TZ` overrides it. [Standalone Hub](STANDALONE_HUB.md) · [Recovery check](../benchmarks/headless_agent.py)
