# Provider status

[All features](../README.md#main-window) · **Where:** the Status view, turned on in Settings → Main · **Systems:** Windows, macOS, Linux

## Summary

The Status view shows what each provider's public status page says: working, degraded or down, with the current incident. It is off by default and the view is hidden in a new profile.

## Details

### Turning it on

Open **Settings → Main**, pick **Status** in the view list, turn on **Show in view switcher**, then turn on **Enable provider status**.

### The view

One row per provider you show: its health, the latest incident or a short summary, the affected parts, counts of incidents and maintenance, and how old the reading is. Selecting a row opens that provider's status page in the browser. A row that hasn't been read says **Not checked**, **Checking status…** or **Status check failed**.

Providers: Claude, OpenAI, OpenCode, Cursor, Factory Droid, Kimi, Copilot, Zed, DeepSeek, Devin, MiniMax (China) and MiniMax (International). DeepSeek writes in two languages, and the app shows the one that fits yours.

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Enable provider status | On, off | Off |
| Refresh status | Manual, every 1, 2, 5, 15 or 30 minutes | Manual |
| Providers shown | A switch for each | All shown |
| Order | Move up or down, **Reset provider order** | The list above |

With **Manual**, the first visit checks once, and later you use Refresh. Timed checks only run while the Status view is visible.

### Network and saved data

Checks go from this computer to the public status pages of the providers you show, over HTTPS, through the network proxy if one is set. Nothing about your usage or accounts is sent. Each request gives up after five seconds and reads at most 512 KiB. Choices are saved in `provider-status.json`; readings are not saved.

### When something goes wrong

A provider that can't be read shows **Status check failed** while the others still show. If another copy of the app holds the settings folder, the view offers **Retry access**.

## How it works

```mermaid
flowchart LR
  A["Status view visible"] --> B["Status::update"]
  B --> C["Worker thread"]
  C --> D["Public status pages"]
  D --> E["Parsers in data.rs"]
  E --> F["Rows on the view"]
```

1. `Status::update` starts a check when the view is visible and one is due.
2. `Status::check` sends the list of shown providers to the worker thread.
3. The worker fetches them at the same time. A change of settings cancels a running check.
4. `Provider::read` parses Statuspage, OpenCode, Instatus or Atom answers into a `Reading`.

### Code preview

From [`src/desktop_status.rs`](../../src/desktop_status.rs):

```rust
fn until_next(refresh: Refresh, previous: Option<Instant>, now: Instant) -> Option<Duration> {
    let Some(previous) = previous else {
        return Some(Duration::ZERO);
    };
    refresh.minutes().map(|minutes| {
        (previous + Duration::from_secs(minutes * 60)).saturating_duration_since(now)
    })
}
```

Without an earlier check one is due now, and after it Manual never schedules another.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/desktop_status.rs`](../../src/desktop_status.rs) | Settings, view and schedule | `Status` |
| [`src/desktop_status/data.rs`](../../src/desktop_status/data.rs) | Provider list and parsers | `Provider` |
| [`src/desktop_status/worker.rs`](../../src/desktop_status/worker.rs) | Requests and limits | `Worker` |

## Limits

- The app shows what the provider publishes; it doesn't test the service itself.
- No alerts or tray marks come from this view.

## More

[Network proxy](network-proxy.md) · [Main window](main-window.md) · [Limits](limits.md) · Guide: [Desktop guide](../DESKTOP_GUIDE.md)
