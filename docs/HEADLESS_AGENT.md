# Headless agent

Run the agent on the machine that has the usage files. On WSL, run it inside the distribution that owns the logs and databases.

```sh
cargo build --release --locked --bin token-monitor-agent
```

Install the pinned Tokscale build for your platform. Put it on your path or pass its location with `--scanner`. The agent scans local usage with Tokscale in offline mode. [Pinned scanner release](https://github.com/Javis603/tokscale/releases/tag/token-monitor-8ec6738d)

Set `TOKEN_MONITOR_RUST_HUB_SECRET` in the environment, then use the address and port of your Hub.

```sh
./target/release/token-monitor-agent --hub http://127.0.0.1:17324 --state-dir ./agent-data --name "Linux agent"
```

Run with `--once` for one upload or `--dry-run` to print a local report. The default interval is five minutes. The agent collects Codex and Claude Code by default. Use `--clients codex,claude,hermes` to include Hermes. List every tool you want in one agent.

If you select Cursor, put its usage exports in `tokscale/cursor-cache` under the agent state directory. A dry run reads a temporary copy of those exports.

## With the desktop app

The app and the agent read the same logs, so only one of them sends the usage of a computer at a time. The agent stops with a message while the app shares its usage or runs a Hub, or while another agent is running. If the agent was first, the app still opens and shows its own usage. It says under **Settings → Multi-device Sync** that the agent is sending, and takes over within 15 seconds after the agent stops.

Both use one device ID, kept in the app’s folder for your user. The usage of one replaces the usage of the other on the Hub, also after you switch. An agent from before this keeps its ID, unless the app already has its own. In that case, remove the old device once under **Settings → Multi-device Sync**.

An agent inside WSL has its own user folder and can’t see the app. Leave out WSL sources in the app when that agent sends them.

## What is sent

The agent sends Today, This Month and All Time usage, estimated cost where the scanner can verify it, and breakdowns by tool and model. Session titles, prompts, transcripts and file paths stay local. When a Hub is offline, the agent keeps its last scan and retries the upload. It scans again once the interval has passed or a new day starts. Days follow the system time zone. On Linux and macOS, `TZ` overrides it. [Standalone Hub](STANDALONE_HUB.md) · [Recovery check](../benchmarks/headless_agent.py)
