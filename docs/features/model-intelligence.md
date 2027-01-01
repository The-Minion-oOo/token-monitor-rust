# Model Intelligence

[All features](../README.md#dashboard) · **Where:** Dashboard window → Model Intelligence tab, after Subscriptions · **Systems:** Windows, macOS, Linux

## Summary

Model Intelligence ranks AI models by score and price, compares them and points to cheaper ones with a similar score. It is a built-in plugin and it starts off. Turn it on under **Settings → Plugins**.

## Details

### Two questions when you turn it on

The app asks what the plugin may do. You can choose **Allow and enable**, **Enable without updates** or **Cancel**. The plugin's settings change both answers later.

| Setting | Choices | Default |
| --- | --- | --- |
| Model Intelligence plugin | On, Off | Off |
| Look for newer model scores online | Allowed or not, set by your answer | Off |
| Use my totals by model | On, Off | Off |

### What the page shows

There are three scores: intelligence, engineering and design. The page ranks models, compares two, lists cheaper alternatives, keeps a shortlist of up to five and shows score history. **My models** and the estimated API cost use your tokens per model for the period and devices chosen in the Dashboard.

A cheaper alternative may be at most 3 points below the chosen model, or 30 on the design score. Prices are US dollars per million tokens, blended at three input tokens to one output token.

If a device hasn't shared the models for the chosen days, the page says so. The app never estimates missing numbers.

### What leaves the computer

Nothing by default. If you allow updates, the app reads one fixed address, `https://raw.githubusercontent.com/Javis603/token-monitor/model-data/v1.json`, at most once an hour while the page is open. It follows no redirect, stops at 1 MiB, uses your [proxy](network-proxy.md) setting and sends nothing about you or your usage. Your totals stay on this computer. The plugin never gets sessions, projects, paths, prompts or device names.

### Scores and saved files

The first scores come with the app, from sources the page names with their dates. A failed or odd answer never replaces saved scores. Newer scores are kept in `model-intelligence.json`, and their history in `model-intelligence-history.json`, in the app's data folder. **Delete saved data** removes them and turns the plugin off.

## How it works

```mermaid
flowchart LR
  P["Packaged scores"] --> M["Monitor<br/>open page"]
  A["Public score file<br/>only if allowed"] --> M
  T["Totals by model<br/>only if allowed"] --> D["Dashboard page"]
  M --> D
  M --> F["Saved scores and history"]
```

1. Opening the tab starts a `Worker` thread, and closing the page ends it.
2. With updates allowed, it downloads the score file and checks it before saving.
3. Totals by model are matched to score names in `usage.rs`.
4. `windows/model_intelligence.rs` draws the ranking, comparison and alternatives.

### Code preview

From [`src/desktop_plugins/model_intelligence/updates.rs`](../../src/desktop_plugins/model_intelligence/updates.rs):

```rust
fn accept(body: &[u8], current: &Scores, package: &Scores, now: DateTime<Utc>) -> Option<Scores> {
    let scores: Scores = serde_json::from_slice(body).ok()?;
    let published = scores.published()?;
    (scores.valid()
        && published <= now + TimeDelta::days(1)
        && scores.generated_at >= current.generated_at
        && !scores.older_than(current)
        && Metric::ALL
            .iter()
            .all(|metric| 2 * scores.count(*metric) >= package.count(*metric)))
    .then_some(scores)
}
```

A download is refused if it is dated ahead, older than what is saved, or missing half the scores the app shipped with.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/desktop_plugins/model_intelligence.rs`](../../src/desktop_plugins/model_intelligence.rs) | Scores and the open page's reader | `Metric` |
| [`src/desktop_plugins/model_intelligence/updates.rs`](../../src/desktop_plugins/model_intelligence/updates.rs) | Download, checks and saved files | `download` |
| [`src/desktop_plugins/model_intelligence/usage.rs`](../../src/desktop_plugins/model_intelligence/usage.rs) | Matching your models to scores | `alias` |
| [`src/windows/model_intelligence.rs`](../../src/windows/model_intelligence.rs) | The page | `draw` |
| [`src/windows/model_intelligence/explorer.rs`](../../src/windows/model_intelligence/explorer.rs) | Alternatives, shortlist, history | `cheaper` |
| [`src/desktop_plugins/windows_settings.rs`](../../src/desktop_plugins/windows_settings.rs) | Switches and the two questions | `consent_ui` |

## Limits

- Scores are published by others and may not match your work.
- There is no button to force a refresh.
- A model name that could mean two models is left unmatched.

## More

Related: [Plugins](plugins.md), [Dashboard](dashboard.md), [Model pricing](model-pricing.md), [Network proxy](network-proxy.md)

Older notes: [PLUGIN_COMPATIBILITY.md](../PLUGIN_COMPATIBILITY.md)
