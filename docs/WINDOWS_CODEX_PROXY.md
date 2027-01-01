# Network proxy on Windows

Open **Settings → General → Advanced → Network proxy**. Enter an HTTP or HTTPS address in **Proxy URL**, such as `http://127.0.0.1:7890`, and choose **Save proxy**. The address uses a host and optional port. Use **Clear proxy** to return to the environment or system proxy.

The proxy applies to AI tool limits, Provider status and Hub sync. Codex, Antigravity, Alibaba, Ark, Muse and Copilot checks run a separate CLI, so the app passes the proxy to that process. This was a Codex-only setting before. If you saved a proxy there, it now covers all of these requests.

## Which route is used

1. The saved proxy. It replaces the proxy environment variables, including `NO_PROXY`.
2. `HTTPS_PROXY`, then `HTTP_PROXY`, then `ALL_PROXY`. `NO_PROXY` lists the hosts to skip.
3. The Windows proxy settings, including a setup script or automatic detection.

An invalid saved proxy blocks these requests until you fix or clear it. I chose that over a direct request because it would ignore the proxy you asked for.

| Request | Route |
| --- | --- |
| AI tool limits and Provider status | Saved proxy, environment, then system |
| Hub sync to a public HTTPS address | Saved proxy, environment, then system |
| Hub on this computer, the local network or Tailscale | Always direct |
| Update check and exchange rates | System proxy only |
| Headless agent uploads | Always direct |

`localhost`, loopback and link-local addresses are direct for every request. A Hub is also direct at a private IPv4 address, a Tailscale address in `100.64.0.0/10`, a unique local IPv6 address, a name without a dot, or a name ending in `.local` or `.ts.net`. The app decides from the address you entered and doesn’t look it up first. A Hub over plain HTTP is always direct, so its secret never goes to a proxy. For a public Hub, the proxy sees the host name and port. The secret stays inside the HTTPS connection.

On macOS and Linux, Provider status follows the environment. macOS then uses the system HTTP or HTTPS proxy. It doesn’t read a setup script or the system exceptions there. The Linux Hub check uses the environment and the same direct addresses.

## Bypass list

In **Bypass proxy for**, separate entries with commas, spaces, or semicolons. Use host names or IP addresses and an optional port. A name also covers its subdomains. Use `*` to skip the proxy for every host. Address ranges such as `10.0.0.0/8` aren’t supported.

For a CLI check, the bypass list supplies `NO_PROXY` alongside the local-host entries. The installed CLI applies the rules.

Use an address without credentials in Settings. If your proxy needs a user name and password, set `HTTPS_PROXY` instead.

## Compare with Javis

I followed the Javis v0.108.0 order, direct addresses and Hub rules. [Javis proxy rules](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/networkProxy.js) · [Javis outbound transport](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/architecture.md#outbound-transport)

- Loopback is direct with an environment proxy too. Javis sends it to the proxy unless `NO_PROXY` lists it.
- Exchange rates follow the system proxy. Javis always connects directly, which fails on a network that requires a proxy.
- An environment proxy can leave out `http://`. Javis rejects that address.

The tests use a local proxy and a separate local target. They check provider, status and Hub requests, the bypass list, a setup script, and that a blocked route never reaches the target.

## Codex replay

I compared the override environment with the pinned Javis v0.108.0 Windows helper. The generated App Server checked those variables, then made a CONNECT request to its loopback test proxy. Two generated accounts reached the same override proxy and kept separate quota histories. The replay also checked restoring inherited routing, a rejected connection, a malformed saved route, and the local Claude Code status line. [Javis proxy environment helper](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/limits/cliEnvironment.js)

| Loopback route | Requests |
| --- | ---: |
| Inherited | 2 |
| Saved override | 4 |
| Proxy returning a failure | 1 |

The replay verifies the environment passed to the child and traffic to the local test endpoints. The installed Codex client’s bypass matching can depend on its version. [Replay script](../benchmarks/windows_proxy.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_proxy_results.json)
