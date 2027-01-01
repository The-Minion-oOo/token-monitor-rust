# Limit history and reset forecast

[All features](../README.md#limits-and-accounts) · **Where:** Limits page; Settings → AI Tool Limits · **Systems:** Windows, macOS, Linux

## Summary

Resting the pointer on a limit opens a small card with how it moved over the last 14 days. A separate, optional forecast for Codex resets comes from codex-resets.com and is off by default. With current Codex and Claude Code sign-ins the history stays empty, see Limits below.

## Details

### The history card

The card opens after the pointer rests for a moment, in its own window beside the app. It shows a trend line and daily bars. A day with no data says **Insufficient data**. A new window after a reset starts a new line, so a reset is not counted as use.

| Setting | Choices | Default |
| --- | --- | --- |
| History card (Settings → AI Tool Limits) | On hover, On click, Off | On hover |
| Quota history (Settings → Window → Edge Dock) | On hover, On click, Off | On hover |
| Reset forecast (Codex) | On, Off | Off |

### What is kept

Codex and Claude readings are kept on this computer under a hashed account identifier, so the file holds no account name. Every reading is kept for six hours, then one per two hours, and after 14 days one per day, for up to 180 days. At most 64 accounts and 8 MiB are kept. Other providers keep their history in `limit-history.json`.

Removed accounts are dropped from that file.

### Reset forecast

With the switch on, Codex limits show a line from codex-resets.com, such as **Reset scheduled**, a percent chance, or **No reset signal**. OpenAI does not provide this data. Selecting it opens the site.

The app sends a plain public request with no account data. It asks only while a view shows the forecast, about every 15 minutes, and retries after 30 seconds with growing waits when it fails. It uses the system proxy, not the proxy saved for Codex checks.

## How it works

```mermaid
flowchart LR
  A["Limit reading"] --> B["Account identifier"]
  B --> C["History file"]
  C --> D["Thin and expire old points"]
  D --> E["Chart"]
  E --> F["Card beside the app"]
  G["codex-resets.com"] --> H["Forecast line"]
```

1. A reading with a known account is recorded by `codex_limits/history.rs`.
2. `thin` and `expire` keep the file small and safe from a wrong clock.
3. `Chart` in `limit_history.rs` splits points into windows and counts changes per day.
4. `limits_view/history.rs` opens and closes the card.
5. `Client::follow` in `reset_forecast.rs` fetches the forecast while it is on screen.

### Code preview

From [`src/windows/limit_history.rs`](../../src/windows/limit_history.rs):

```rust
/// Whether `b` is a later reading of the same window before its reset.
pub(super) fn same_cycle(a: &Point, b: &Point) -> bool {
    let resets = match (a.2, b.2) {
        (Some(first), Some(second)) => (first - second).abs() <= SAME_RESET && first > b.0,
        (None, None) => true,
        _ => false,
    };
    resets && b.1 >= a.1
}
```

Two readings belong together only if the reset time matches and use has not gone down.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/limit_history.rs`](../../src/windows/limit_history.rs) | Days, bars and trend | `Chart` |
| [`src/windows/codex_limits/history.rs`](../../src/windows/codex_limits/history.rs) | Codex and Claude history files | `thin` |
| [`src/windows/limits_view/history.rs`](../../src/windows/limits_view/history.rs) | The card and its window | `history_window` |
| [`src/windows/reset_forecast.rs`](../../src/windows/reset_forecast.rs) | Forecast requests | `Client` |

## Limits

- Known bug: with current Codex and Claude Code sign-ins the history stays empty, [issue 671](https://github.com/The-Minion-oOo/token-monitor-rust/issues/671). Current Codex no longer sends the user ID the history needs, and the Claude Code usage command names no account.
- Nothing is recorded while the app is closed.
- The forecast is a third-party estimate.

## More

- [Limits page](limits.md)
- [Limit checks](limit-checks.md)
- [Edge Dock](edge-dock.md)
- [Quota history on Windows](../WINDOWS_QUOTA_HISTORY.md)
