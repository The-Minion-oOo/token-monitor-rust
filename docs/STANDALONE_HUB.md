# Standalone Hub

Build the console app on Linux or Windows. It runs without the desktop window or Tokscale.

```sh
cargo build --release --locked --bin token-monitor-hub
```

`token-monitor-agent hub` runs the same Hub with a saved setup and a dashboard in the terminal. [Setup and dashboard](HEADLESS_AGENT.md#set-it-up-in-a-terminal)

Set `TOKEN_MONITOR_RUST_HUB_SECRET` in the environment before starting. Use at least 16 random characters. A shorter secret still works, but the Hub warns about it because it can be guessed. Use the same secret when connecting a client. A service manager can supply it to the process.

On Linux, run `./target/release/token-monitor-hub --state-dir ./hub-data`. On Windows, run `target\release\token-monitor-hub.exe --state-dir .\hub-data` from PowerShell. The default listen address is `127.0.0.1:17324`. Use `--bind <IPv4:port>` with a private LAN or Tailscale IPv4 address when another device needs access.

In the Windows app, save the address and secret under **Settings → Multi-device Sync**. The Hub is ready to connect before any device uploads usage. **Share local usage with this Hub** in the same form is on, so the first upload follows by itself. [Saved Hubs](WINDOWS_SAVED_HUBS.md)

Use the same state directory and secret after a restart to keep shared settings, subscriptions, title consent, and the device records that accompany completed range pages. Other producer snapshots, incomplete pages, and upload baselines are rebuilt as devices report again. Title sharing starts off and requires `--session-titles` on the Hub and consent on the producer. [Producer uploads](WINDOWS_HUB_UPLOADS.md)

The Hub serves up to 512 connections at a time. It closes a connection that sends nothing for 10 seconds, or one that makes no progress for 75 seconds. Live streams stay open through their 30-second heartbeat. After five wrong secrets within a minute of each other, the answers to further wrong ones take up to two seconds each and leave one after another. Up to five wait, and any more get status 429 at once. A request with the right secret never waits. [Connection check](../benchmarks/hub_connections.py)

The Hub’s answer at `/api/health` includes the Rust package version under `hubBuild`. The top-level `version` still identifies the protocol. The answer also names its license and links to its source code. If you change the Hub and let other people use it over a network, AGPL 3.0 asks you to offer them your source. Set `repository` in `Cargo.toml` to its address before building.

Use Ctrl+C to stop the foreground process. A Linux service manager can also send SIGTERM. [Startup and restart check](../benchmarks/standalone_hub.py)
