# Discord activity

[All features](../README.md#settings) · **Where:** Settings → General → Integrations · **Systems:** Windows, macOS, Linux

## Summary

Show today's tokens, estimated cost and most-used tool in your Discord activity. It's off, and it needs the ID of a Discord application that you register yourself.

## Details

### Turning it on

1. Open **Application ID and details** and enter your application ID.
2. Check the **Activity preview**.
3. Turn on **Share usage with Discord**.

The Discord desktop app must be running. The ID can only be edited while sharing is off.

| Setting | Choices | Default |
| --- | --- | --- |
| Share usage with Discord | On, Off | Off |
| Discord application ID | Your app's number | Empty |
| Include most-used tool | On, Off | On |
| Include estimated cost | On, Off | On |
| Include running time and app link | On, Off | On |
| Count all devices (with a Hub) | On, Off | Off |

These are the defaults of a new profile. A saved choice stays as it is.

### What others see

| Part | Text |
| --- | --- |
| First line | Today's tokens, with the top tool if included, or "No usage today" |
| Second line | "Estimated … today" when every token of the day has a price |
| Extra | Time since sharing started and a **View on GitHub** button to this app |

### What leaves the computer

Only the parts above, plus your application ID. The app hands them to the Discord app on this computer over its local connection, and Discord shows them to others. No prompts, project names, session titles or keys.

### Status and errors

| Status | Meaning |
| --- | --- |
| Waiting for Today's usage | No current numbers yet |
| Connecting to Discord… | Trying the local connection |
| Sharing activity | Discord has it |
| Waiting for Discord | Discord isn't reachable, it tries again every 30 seconds |

The activity is cleared when you turn sharing off, quit, or there are no current numbers (an old day, saved data or a stale Hub). It is updated at most every 15 seconds. If turning it off can't be saved, sharing still stops for this run and you can retry.

### What is saved

`discord-presence.json` in the app's data folder. Only one copy of the app per profile can use it at a time.

## How it works

```mermaid
sequenceDiagram
  participant App as App
  participant P as Presence
  participant W as Worker thread
  participant D as Discord app
  App->>P: today's summary
  P->>W: Request with activity
  W->>D: handshake with application ID
  W->>D: set activity
  W->>D: clear activity
```

1. `discord_today` in `src/windows.rs` builds a `Today` from the current snapshot.
2. `Presence::update` turns it into a `Request` with an expiry at the end of the day.
3. `Worker` runs on its own thread and talks through `Rpc`.
4. Windows uses the `discord-ipc` named pipes, macOS and Linux the matching sockets.

### Code preview

From [`src/discord_presence/worker.rs`](../../src/discord_presence/worker.rs):

```rust
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const MESSAGE_TIMEOUT: Duration = Duration::from_secs(1);
const UPDATE_INTERVAL: Duration = Duration::from_secs(15);
const RECONNECT_INTERVAL: Duration = Duration::from_secs(30);
const CLOCK_CHECK: Duration = Duration::from_secs(60);
```

These set how long a connection may take and how often the activity is sent again.

From [`src/discord_presence.rs`](../../src/discord_presence.rs):

```rust
        let state = self
            .estimate
            .as_ref()
            .filter(|_| include_estimate)
            .map(|price| format!("Estimated {price} today"));
```

The cost line appears only when there is an estimate and you included it.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/discord_presence.rs`](../../src/discord_presence.rs) | Settings, consent and the activity text | `Presence` |
| [`src/discord_presence/worker.rs`](../../src/discord_presence/worker.rs) | Connects, sends and retries | `Worker` |
| [`src/discord_presence/ipc.rs`](../../src/discord_presence/ipc.rs) | Discord's local protocol | `Endpoint` |

## Limits

- The activity text is always in English.
- It hasn't been checked in a signed-in Discord client yet.

## More

[Network proxy](network-proxy.md) · [Shared data](shared-data.md) · [Model pricing](model-pricing.md)

Older notes: [Desktop guide](../DESKTOP_GUIDE.md)
