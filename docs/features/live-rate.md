# Live token rate

[All features](../README.md#what-gets-counted) · **Where:** Settings → Appearance, then the middle of the footer · **Systems:** Windows, macOS, Linux

## Summary

The footer can show how fast your tools are generating tokens right now. It is off until you turn on **Show live token rate**. The number only moves when a tool records both the tokens and the time a reply took.

## Details

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Show live token rate | On, off | Off |
| Include other devices in the live rate | On, off (shown once the rate is on) | On |
| Unit (click the rate) | tok/s, TPM | tok/s |

**tok/s** is output tokens per second. **TPM** is all tokens per minute. The same unit choice applies to the average beside the Σ mark in the title bar, which appears under the pointer or with keyboard focus and covers the range on screen.

### What you see

| State | When |
| --- | --- |
| Waiting for activity | No reading yet |
| Live | New timed usage in the last eight seconds |
| Idle | The last reading, dimmed, for up to three minutes after it |

Move the pointer over the rate, or reach it with Tab, to open its card. It has both units, a curve of the readings of the last five minutes and the rate of each model. With other devices included, their models are listed under their device name. Escape closes the card. The Dashboard's velocity card uses the same readings.

### Edges

The first scan only sets a starting point, so nothing shows until new usage arrives. If the counts go down (a removed log or a reset), the app starts a new baseline instead of showing a wrong rate. Without a Hub, or if no other device is connected, the rate is for this computer alone.

The rate is not saved. It is recomputed from new reports after a restart, and only the unit and the two switches are kept, in `home-layout.json`.

## How it works

```mermaid
flowchart LR
    Scan["Today scan<br/>with durations"] --> Counters["Counters per model"]
    Counters --> Tracker["live_rate Tracker"]
    Tracker --> Pill["Footer rate and card"]
    Tracker --> Dash["Dashboard velocity"]
    Hub["Other devices via Hub"] --> Fleet["Fleet reading"]
    Tracker --> Fleet
    Fleet --> Pill
```

1. A Today scan carries timed tokens, timed output tokens and a total duration for each model.
2. `Tracker::observe` compares them with the previous scan and keeps the difference as a sample that lasts `ACTIVE_FOR`.
3. `Tracker::latest` gives the current reading, or the last one while it is still shown.
4. `TrayApp::live_rate_ui` chooses the local reading or the combined one from other devices, and `Pill` draws it.
5. Between full scans, `usage/live_totals.rs` moves the totals of wider ranges with Today's changes. See [History](history.md).

### Code preview

From [`src/live_rate.rs`](../../src/live_rate.rs):

```rust
    /// The rate of some timed usage.
    pub fn of(self, usage: Counters) -> f64 {
        if usage.total_duration_ms == 0 {
            return 0.0;
        }
        let ms = usage.total_duration_ms as f64;
        match self {
            Self::TokensPerSecond => usage.timed_output_tokens as f64 * 1000.0 / ms,
            Self::TokensPerMinute => usage.timed_tokens as f64 * 60_000.0 / ms,
        }
    }
```

This is the whole calculation: output tokens per second, or all tokens per minute, over the recorded duration.

From [`src/live_rate.rs`](../../src/live_rate.rs):

```rust
pub(crate) const ACTIVE_FOR: Duration = Duration::from_secs(8);
/// How long the last reading stays up after the activity ends.
const SHOWN_FOR: Duration = Duration::from_secs(180);
pub const HISTORY: Duration = Duration::from_secs(300);
const HISTORY_SAMPLES: usize = 60;
```

These set how long a reading is live, how long it stays on screen and how much history the curve has.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/live_rate.rs`](../../src/live_rate.rs) | Samples, expiry and history | `Tracker` |
| [`src/windows/token_rate.rs`](../../src/windows/token_rate.rs) | Footer rate, card and title average | `Pill` |
| [`src/windows/rate_chart.rs`](../../src/windows/rate_chart.rs) | The curve | `Drawn` |
| [`src/usage/live_totals.rs`](../../src/usage/live_totals.rs) | Keeps wider totals current | `live_models` |
| [`src/windows/home.rs`](../../src/windows/home.rs) | The two switches | `live_rate_setting` |

## Limits

- Tools that record no reply duration add to the totals but not to the rate.
- The history holds at most 60 readings.

## More

[Usage collection](collection.md), [Dashboard](dashboard.md), [Devices](devices.md), [Main window](main-window.md). Test results: [live rate](../WINDOWS_LIVE_RATE.md).
