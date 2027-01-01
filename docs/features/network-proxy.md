# Network proxy

[All features](../README.md#settings) · **Where:** Settings → General → Advanced → Network proxy · **Systems:** Windows, macOS, Linux

## Summary

Send the app's requests through an HTTP or HTTPS proxy. Leave it empty and the app uses your environment variables or system proxy. If a saved proxy is invalid, those requests are blocked rather than sent directly.

## Details

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Proxy URL | Host and optional port, such as `http://127.0.0.1:7890` | Empty |
| Bypass proxy for | Hosts or IP addresses, separated by commas, spaces or semicolons | Empty |

**Save proxy** applies to the next request. **Clear proxy** goes back to the environment or system proxy. The line above the fields says which one is in use.

Addresses with a user name, password or path are refused. This field has no place for a proxy login. A bypass name also covers its subdomains, and `*` bypasses everything. Ranges such as `10.0.0.0/8` aren't accepted.

### Which route wins

1. The saved proxy. It replaces the proxy variables, including `NO_PROXY`.
2. `HTTPS_PROXY`, `HTTP_PROXY` or `ALL_PROXY`, with `NO_PROXY`.
3. The system proxy (on Windows also a setup script or automatic detection).

### What goes where

| Request | Route |
| --- | --- |
| AI tool limits, Provider status, Hub sync to a public HTTPS address | The order above |
| Command line tools run for limit checks | They get the saved proxy in their environment |
| A Hub on this computer, your network or Tailscale, or over plain HTTP | Always direct |
| Update check and exchange rates | System proxy only |
| Headless agent | Always direct |

`localhost`, loopback and link-local addresses are always direct.

### What is saved and sent

The address and bypass list are in `codex-proxy.json` in the app's data folder (the name is from when it was only for Codex). For HTTPS, a proxy sees the host name and port, not what's inside.

### Errors

An address that doesn't parse isn't saved, and you're told why. An unreadable or invalid saved file is shown as invalid, and requests stay blocked until you save or clear it.

## How it works

```mermaid
flowchart LR
  S["codex-proxy.json"] --> A["ACTIVE route"]
  E["Environment"] --> P["Policy"]
  A --> P
  Y["System proxy"] --> P
  P --> H["reqwest and WinHTTP requests"]
  A --> C["Provider command line tools"]
```

1. `proxy::Settings::open` reads and validates the file, and `activate` makes it the current route.
2. `proxy::policy` builds a `Policy` from the saved route, else the environment.
3. `Policy::route` picks direct, system, proxy or blocked for each address.
4. `Policy::hub_client` keeps local and plain HTTP Hubs direct.
5. `proxy::apply` sets the variables for a command line tool.

### Code preview

From [`src/windows/proxy.rs`](../../src/windows/proxy.rs):

```rust
fn policy_for(saved: SavedRoute, env: impl Fn(&str) -> Option<String>) -> Policy {
    match saved {
        Ok(Some(route)) => Policy::fixed(&route.address, &route.bypass),
        Ok(None) => Policy::from_env(env),
        Err(_) => Policy::blocked(),
    }
}
```

A saved proxy wins, no saved proxy falls back to the environment, and a broken one blocks.

From [`src/outbound.rs`](../../src/outbound.rs):

```rust
    pub fn hub_client(&self, hub: &Url) -> ClientBuilder {
        if hub.scheme() == "http" || is_private_hub(hub) {
            Client::builder()
                .redirect(redirect::Policy::none())
                .no_proxy()
        } else {
            self.client()
        }
    }
```

A plain HTTP Hub secret never goes through a proxy.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/proxy.rs`](../../src/windows/proxy.rs) | The setting, checks and command environment | `Saved` |
| [`src/outbound.rs`](../../src/outbound.rs) | Chooses the route for each address | `Policy` |
| [`src/outbound/system.rs`](../../src/outbound/system.rs) | Reads the Windows proxy settings | `route` |
| [`src/windows/http.rs`](../../src/windows/http.rs) | Provider requests, also the pause after a 429 or 503 | `get_public` |

## Limits

- No SOCKS address in this field. Only HTTP and HTTPS.
- On macOS, setup scripts and system exceptions aren't read.
- A command line tool applies the bypass list by its own rules.

## More

[Limit checks](limit-checks.md) · [Provider status](provider-status.md) · [Connect to a Hub](connect-to-a-hub.md) · [Updates and support](updates-and-support.md)

Test results: [Windows network proxy](../WINDOWS_CODEX_PROXY.md)
