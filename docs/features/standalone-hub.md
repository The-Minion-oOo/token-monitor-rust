# Standalone Hub

[All features](../README.md#phone-and-other-computers) · **Where:** command line, `token-monitor-hub` · **Systems:** Windows, macOS, Linux

## Summary

`token-monitor-hub` is the Hub without the app window, for a machine that stays on. It listens on this computer only unless you give it another address, and it will not start without a secret.

## Details

### Building and starting

```sh
cargo build --release --locked --bin token-monitor-hub
```

Set the secret in the `TOKEN_MONITOR_RUST_HUB_SECRET` environment variable, then run the program. A secret under 16 characters works but gets a warning.

### Options

| Option | What it does | Default |
| --- | --- | --- |
| `--bind <IPv4:port>` | Address to listen on: loopback, private or Tailscale | `127.0.0.1:17324` |
| `--state-dir <directory>` | Where the Hub keeps its files | `hub-data` |
| `--session-titles` | Let devices send session titles | Off |
| `--help`, `-h` | Print the usage line | |

Any other option is an error.

### What is kept

The state folder holds shared settings, the subscription list, title permissions and completed range pages. A lock file, `.hub.lock`, stops two Hubs from using one folder.

### Stopping

Ctrl+C stops it. On Windows, closing the window or shutting down also works. On Linux and macOS it answers the usual stop signals.

### With a dashboard

`token-monitor-agent hub` runs the same Hub with a saved setup and a terminal dashboard. See [Headless agent](headless-agent.md).

### Reaching it

Devices connect with the secret, over your private network or Tailscale. For the internet, put your own HTTPS reverse proxy in front. The routes are listed in [Host a Hub](host-a-hub.md).

## How it works

```mermaid
flowchart LR
  A["Command line"] --> B["Options::parse"]
  C["Secret from environment"] --> D["Check address and secret"]
  B --> D
  D --> E["Lock the state folder"]
  E --> F["Start the Hub"]
  F --> G["Wait for a stop signal"]
```

1. `src/bin/token-monitor-hub.rs` calls `run_hub`.
2. `Options::parse` in `src/standalone.rs` reads the options.
3. The secret comes from the environment only, never from the command line.
4. The state folder is locked, then the same server as in the app starts from `src/hub.rs`.
5. `Shutdown` waits for a stop signal and closes the Hub.

### Code preview

From [`src/standalone.rs`](../../src/standalone.rs):

```rust
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--help" | "-h") => return Ok(None),
                Some("--bind") => {
                    options.bind = args
                        .next()
                        .and_then(|value| value.into_string().ok())
                        .ok_or_else(|| {
                            usage_error("Enter an IPv4 address and port after --bind.")
                        })?;
                }
                Some("--state-dir") => {
                    options.state = args
                        .next()
                        .filter(|path| !path.is_empty())
                        .map(PathBuf::from)
                        .ok_or_else(|| usage_error("Enter a directory after --state-dir."))?;
                }
                Some("--session-titles") => options.session_titles = true,
                _ => return Err(usage_error("Unknown Hub option.")),
            }
        }
        Ok(Some(options))
```

This is the whole option list: anything else stops the program.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/standalone.rs`](../../src/standalone.rs) | Options, startup and shutdown | `Options` |
| [`src/bin/token-monitor-hub.rs`](../../src/bin/token-monitor-hub.rs) | The program entry | `main` |
| [`src/hub.rs`](../../src/hub.rs) | The server itself | `routes` |
| [`src/hub/listener.rs`](../../src/hub/listener.rs) | Connection limits | `Bounded` |

## Limits

- The standalone Hub collects nothing on its own. Devices have to upload to it.
- No built-in HTTPS.
- It does not start by itself at boot. Use your system's service manager.
- IPv4 only.

## More

- [Host a Hub](host-a-hub.md)
- [Connect to a Hub](connect-to-a-hub.md)
- [Headless agent](headless-agent.md)
- [Standalone Hub notes](../STANDALONE_HUB.md)
