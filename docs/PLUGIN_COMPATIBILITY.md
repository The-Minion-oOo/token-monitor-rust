# Plugin compatibility

Token Monitor has three official plugins, and I built all three into the Rust app: Quota alerts, Model Intelligence and OpenAI API Credits. They are listed under **Settings → Plugins** with a switch each. All of them are off until you turn them on, and there is no file to download or install.

| Plugin | What the Rust app has | Open work |
| --- | --- | --- |
| Quota alerts | Alerts when a session window of any provider is low, recovered, or full. | Notifications on macOS and Linux. |
| Model Intelligence | Its Dashboard page, with the scores that came with the app, newer scores, score history, and **My models**. | The **Refresh now** button. |
| OpenAI API Credits | What is left in AI Tool Limits, with the session you paste, and the two ways to show it. | A check with a real account. |

**Settings** opens the choices of a plugin. You can make them before you turn it on. A plugin that is off does nothing: it adds no page, sends no request and shows no alert. **More plugin actions → Enable plugins** pauses all of them and keeps every switch as it is. **Delete saved data** turns a plugin off and deletes its choices and its files. If you installed a plugin from a file with an earlier version, it keeps its switch and its choices.

If a plugin causes trouble, choose **Restart without plugins** in the tray menu. Every plugin keeps its settings, and the next normal start uses them again.

## Quota alerts

Choose low quota, recovery, or both, and where the alerts show. Everything starts off. **Show alerts in Codex Limits** shows a line on the Limits page while it is open, only for the selected Codex profile. A profile that had it on keeps it and gets nothing else. **Show alerts as Windows notifications** is a choice of its own for every provider. The app then looks at the session window of every account in AI Tool Limits, also while its windows are closed. That includes accounts that only another device reads. The alerts use the readings the app has anyway. For Codex and Claude Code they also keep the reading going that the tray uses. No reading or alert leaves the computer. An account whose name is a mail address is called by its number in an alert.

Each window says once that it is low, that it recovered, and that it is full, also after a restart. The next window counts as a new one, and so does one that was full in between. Javis’s plugin warns again whenever a window falls below the threshold after a recovery. If a reading doesn’t say whose it is, as with Claude Code, the app only warns about a low quota, because another account could have caused the rise.

Notifications come from the tray icon, so they need it to be shown, and they respect Do Not Disturb. **Send test notification** shows one without changing anything. Several alerts at once share one notification. Turning the plugin off stops them.

## OpenAI API Credits

Turn the plugin on. It asks nothing by itself. OpenAI then appears under **Settings → AI Tool Limits**. Turn it on there and add an account with the Authorization value and the organization ID from the billing page of the OpenAI Platform. The form says where to find both. It needs a session of the website and refuses an API key.

The app sends the session only to `https://api.openai.com/v1/dashboard/billing/credit_grants`, the address that Javis’s plugin uses. It follows no redirect and uses your proxy setting. The session is encrypted for the current Windows user like the other credentials.

The page shows what is left as a share of the credits you can use now, with the amounts and the dates when they expire. If you also bought credits, or the grants don’t add up to the balance, OpenAI doesn’t say what the whole is, so only the balance is shown. **Balance only** in the settings of the plugin always does that.

As in Javis’s app, these credits stay on this computer. They have no history and don’t go to a Hub. While the plugin is off, the app asks nothing and hides OpenAI, and the saved session stays. **Delete saved data** deletes the session too. I tested this with generated answers and haven’t checked it with a real account.

## Model Intelligence

Turn the plugin on. Its page opens as a tab of the Dashboard window, after Subscriptions. It ranks models by score and price, compares two of them, finds cheaper alternatives, and keeps a shortlist of up to five models.

Before the plugin is enabled, the app asks two questions. Both are off until you agree, and **Settings** of the plugin changes them later.

- **Look for newer model scores online.** While the page is open, the app reads `https://raw.githubusercontent.com/Javis603/token-monitor/model-data/v1.json` at most once an hour. It uses your proxy setting, follows no redirect, and stops at 1 MiB. The request has nothing about you or your usage. Without it, or when a check fails, the page shows the last saved scores with their date. A failed or odd answer never replaces saved scores or their history.
- **Use my totals by model.** **My models** and the cost estimate need the tokens of each model in the chosen period and devices. The plugin never gets sessions, projects, paths, prompts, credentials, or device names. The totals stay on this computer.

This computer has totals by model for all seven periods. Other devices send them for Today, This Month, and All Time. For Yesterday, This Week, Last 7 Days, and Last 30 Days, the app adds up the models in the daily history of each device. If a device doesn't share its history, or one of those days has no models, the page says that a device hasn't shared them. It shows **Model usage unavailable** when the numbers of a device are missing or don't add up. The app never estimates them.

The first scores come with the app. They are the ones Javis publishes with the plugin, from the OpenRouter Data API (Artificial Analysis and Design Arena, CC BY 4.0) and models.dev (MIT). The page names these sources with their dates.

Turning the plugin off removes its tab and stops its checks. **Delete saved data** deletes the newer scores and their history.

## Plugins with their own code

Community plugins can't be added. In Javis a plugin's JavaScript runs inside the app's window, and an optional backend runs in Node. Rust has neither, and adding them would let a package read or send more than you agreed to. The official plugins above are drawn by the app itself.

A Dashboard card and the shared controls are part of that code. The manifest names only the place and the title of a card. Its content comes from a function in the plugin, which builds buttons, tables and charts with the controls Javis hands it. So there is nothing Rust could draw from data alone. None of the official plugins in v0.114.0 has a card.

These parts of the plugin API are left out: Dashboard cards and their order, author styles and skins, and custom tray actions. [Plugin API](https://github.com/Javis603/token-monitor/blob/v0.113.0/docs/plugins/README.md)

The `plugin_manifest` example reads the manifest of a format 2 package and returns the same hashes as Javis. The app doesn't use it. [Package format](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/plugins/package.js)

```sh
cargo run --locked --example plugin_manifest -- path/to/plugin.tmplugin
```
