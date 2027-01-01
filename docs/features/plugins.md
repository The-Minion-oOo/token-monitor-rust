# Plugins

[All features](../README.md#settings) · **Where:** Settings → Plugins · **Systems:** Windows, macOS, Linux

## Summary

Plugins are three optional features built into the app: Model Intelligence, Quota alerts and OpenAI API Credits. Each one is off until you turn it on. You cannot add other plugins.

## Details

### The Plugins page

Each plugin has a switch, its **Settings** and **Delete saved data**, which asks before it turns the plugin off and removes its data. **More plugin actions** has **Enable plugins** to pause all of them and **Reload**. **User guide** opens the guide.

If a plugin causes trouble, **Restart without plugins** in the tray menu starts the app with all of them off. Your settings stay. Choices are saved in `plugins.json`.

Model Intelligence has [its own page](model-intelligence.md).

### Quota alerts

Warns when the session window of a provider is running low, and when it recovers or is full.

| Setting | Choices | Default |
| --- | --- | --- |
| Low-quota alerts | On, Off | Off |
| Alert below remaining (%) | 1 to 99 | 10 |
| Quota recovery / full alerts | On, Off | Off |
| Show alerts in Codex Limits | On, Off | Off |
| Show alerts as Windows notifications | On, Off | Off |

Notifications work on Windows, macOS and Linux, even though the label says Windows. They come from the tray icon, so it has to be shown. On macOS the system asks once, and only the packaged app can notify. **Send test notification** changes nothing else.

An alert is raised once per window. A reading older than 15 minutes raises none. An account with no name only warns when low. Alerts use readings the app already has, and nothing is sent away.

### OpenAI API Credits

Adds your prepaid API balance to the limit pages, as **Progress bar and balance** or **Balance only**. Under AI Tool Limits → OpenAI you paste the Authorization value and organization ID from a request of the billing page. This is a website session, not an API key, so it has to be pasted again when it expires.

It is sent only to api.openai.com, and saved encrypted on this computer. **Delete saved data** removes it.

## How it works

```mermaid
flowchart LR
  A["plugins.json"] --> B["Plugin switches"]
  B --> C["Quota alerts monitor"]
  D["Limit readings"] --> C
  C --> E["Limits page line"]
  C --> F["Tray notification"]
  B --> G["OpenAI credits check"]
  G --> H["api.openai.com"]
```

1. `desktop_plugins.rs` loads the saved choices. Safe mode leaves every plugin off.
2. `windows_settings.rs` draws the Plugins page.
3. The monitor in `quota_alerts.rs` compares each new reading with its ledger of alerts already given.
4. Each system's tray file shows the notification.
5. With OpenAI API Credits on, the provider list offers OpenAI.

### Code preview

From [`src/desktop_plugins/quota_alerts.rs`](../../src/desktop_plugins/quota_alerts.rs):

```rust
let kind = if reading.remaining < threshold {
    let told = legacy_low || goes_on.is_some() || ledger.knows_unnamed(&reading);
    if goes_on.is_none() {
        let low = Low {
            at: reading.checked,
            reset: reading.reset,
            still: true,
        };
        ledger.low.insert(key, low);
    }
    (!told && preferences.low_quota).then_some(Kind::Low)
```

A low alert is only given when no earlier one still covers this window and the switch is on.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/desktop_plugins.rs`](../../src/desktop_plugins.rs) | Which plugins are on, saved choices | `Preferences` |
| [`src/desktop_plugins/windows_settings.rs`](../../src/desktop_plugins/windows_settings.rs) | Settings page | `preferences_ui` |
| [`src/desktop_plugins/quota_alerts.rs`](../../src/desktop_plugins/quota_alerts.rs) | When an alert is given | `Ledger` |
| [`src/windows/tool_limits/web.rs`](../../src/windows/tool_limits/web.rs) | OpenAI credits request | `check` |

## Limits

- Alerts cover the session window only.
- The app has to be running.
- No plugin can be installed from outside.
- A pasted OpenAI session expires.

## More

- [Model Intelligence](model-intelligence.md)
- [Tool limits](tool-limits.md)
- [Tray](tray.md)
- [Plugin compatibility](../PLUGIN_COMPATIBILITY.md)
