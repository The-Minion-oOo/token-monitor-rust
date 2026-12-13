# Codex proxy routing on Windows

Open **Settings → AI Tool Limits → Proxy for Codex checks**. Enter an HTTP or HTTPS proxy origin, such as `http://127.0.0.1:7890`, and save it. The address uses a host and optional port. Use **Use inherited routing** to return to Codex’s regular environment settings.

For a saved route, the app sends the same address as `HTTP_PROXY` and `HTTPS_PROXY` to the Codex App Server process. The saved bypass list supplies `NO_PROXY` alongside the local-host entries. Separate entries with commas, spaces, or semicolons. Use host names or IP addresses and an optional port. The installed Codex client applies the environment rules.

Use an address without credentials in Settings. For authenticated routing, use the environment supported by your Codex setup. Invalid saved routes stop the quota check and show the setup hint in Codex Limits.

## Windows replay

I compared the override environment with the pinned Javis v0.108.0 Windows helper. The generated App Server checked those variables, then made a CONNECT request to its loopback test proxy. Two generated accounts reached the same override proxy and kept separate quota histories. The replay also checked restoring inherited routing, a rejected connection, a malformed saved route, and the local Claude Code status line. [Javis proxy environment helper](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/limits/cliEnvironment.js)

| Loopback route | Requests |
| --- | ---: |
| Inherited | 2 |
| Saved override | 4 |
| Proxy returning a failure | 1 |

The replay verifies the environment passed to the child and traffic to the local test endpoints. The installed Codex client’s bypass matching can depend on its version. [Replay script](../benchmarks/windows_proxy.py) · [Raw results](../benchmarks/windows_proxy_results.json)
