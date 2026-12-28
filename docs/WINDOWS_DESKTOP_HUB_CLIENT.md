# Connect Windows to an existing Hub

Open **Settings → Multi-device Sync** and set **Sync method** to **Connect to a hub**. Enter the Hub URL and secret, then choose **Save**. The panel shows the connection state, the devices on the Hub and its Today total. Hosting a Hub is a separate method, so choosing one turns the other off. Choose **Local only** to end the connection and clear the displayed remote usage. [Saved Hubs](WINDOWS_SAVED_HUBS.md)

HTTPS uses the Windows certificate store. For HTTP, use a loopback address, a trusted private LAN address, or a Tailscale IPv4 address. HTTP on a regular LAN sends the secret and data without HTTPS encryption. A public HTTPS Hub follows the network proxy, while a Hub on your own network stays direct. [Proxy routing](WINDOWS_CODEX_PROXY.md)

## Updates and recovery

The receiver reads the authenticated stats stream. Each connection starts with a complete snapshot. The Rust Hub and Javis v0.108.0 both provide subsequent complete updates when the client uses the default stream. The panel shows the last reading while retrying a dropped connection. A rejected secret clears the remote reading and stops retries until the next connection. [Javis Hub API](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/API.md) · [Server-sent events](https://html.spec.whatwg.org/multipage/server-sent-events.html)

## Hub build

Choose **Check Hub build** while connected to see the Hub type and build status. A Rust Hub reports its package version. Node and Cloudflare Worker builds are compared with the Javis v0.114.0 registry. The check uses the Hub's public health response, without its secret. The result clears when the connection changes.

## Shared sessions

Open **Sessions** and choose a Hub device under **Session source**. Yesterday, This Week, Last 7 Days and Last 30 Days show the selected device’s dates and token total. Choose **This computer** to return to local history.

**Show shared titles** starts off. It displays titles only when the producer and Hub allowed that revision to share them. If the producer changes title consent, choose **Show shared titles** again. The list clears on disconnect, device removal or a revision change. Shared sessions are read-only. [Windows receiver replay](../benchmarks/windows_hub_session_receiver.py)

## Windows replay

I used separate loopback Hubs and an isolated Windows client. The Rust Hub collected generated local logs. The pinned Javis Node Hub received generated uploads. The client itself continued to publish its own 350 tokens while connected to each remote Hub.

| Hub | First Today snapshot | Live update | After Hub restart | Next live update |
| --- | ---: | ---: | ---: | ---: |
| Rust | 350 | 560 | 770 | 980 |
| Javis v0.108.0 | 100 | 210 | 390 | 450 |

Both tested routes recovered after the server process stopped and delivered another update. A user disconnect cleared the displayed remote snapshot and both servers rejected the wrong secret. The loopback update times include a file append and scan with the Rust Hub and a direct upload with the Javis Hub. [Replay script](../benchmarks/windows_desktop_hub_client.py) · [Raw results](../benchmarks/windows_desktop_hub_client_results.json)

## Windows usage regression

I reran the 3,160-log Codex and Claude Code workload on Windows build 26300 with the desktop receiver disconnected. Both sets of results record the executable built from `7593f67edb8293f1d83b2d7e04f605e460c387b0` and the pinned scanner.

| Measurement | Result | Samples |
| --- | ---: | --- |
| Cold usage ready | 3,398.5 ms median | 2 starts |
| Warm usage ready | 227.5 ms median | 2 starts |
| Live usage update | 1,936 ms median | 4 edits |
| Dashboard private memory | 141.1 MiB | 5-second interval |
| Hidden private memory | 142.6 MiB | 5-second interval |
| Hidden CPU | 19.4 CPU seconds per minute | 5-second interval, extrapolated |

[Raw Windows benchmark](../benchmarks/windows_desktop_hub_client_legacy_rust_results.json) · [Benchmark runner](../benchmarks/windows_baseline.py)
