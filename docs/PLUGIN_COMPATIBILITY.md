# Plugin compatibility

I used Quota alerts from Javis v0.108.0 to check how an existing plugin fits the Rust app. It has one Settings view, a JavaScript backend, and its own three-field settings schema. The manifest suggests running in the background. Low quota and recovery alerts start off, with the threshold set to 10%. [Quota alerts source](https://github.com/Javis603/token-monitor/tree/v0.108.0/plugins/quota-alerts)

The Rust package check reads format 2 manifests, verifies declared files, and returns the same package and content hashes as Javis. I checked Quota alerts, OpenAI API Credits, and the upstream placement fixture. I also ran the original Quota alerts UI and backend tests with generated data and test notifications. [Package format](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/plugins/package.js) · [Quota alerts tests](https://github.com/Javis603/token-monitor/tree/v0.108.0/tests/plugin-quota-alerts)

| Package | Verified in Rust | Open work |
| --- | --- | --- |
| Quota alerts | Native Settings view on Windows, macOS, and Linux. Windows notifications when a session window of any provider is low, recovered, or full. | Notifications on macOS and Linux. |
| Model Intelligence 0.1.0 | Its Dashboard page on Windows, with the scores of the package, newer scores, score history, and **My models**. | The **Refresh now** button. |
| OpenAI API Credits | What is left in AI Tool Limits on Windows, with the session you paste, and the two ways to show it. | A check with a real account, macOS, and Linux. |
| Placement fixture | The package review shows six declared surfaces and nine targets. | Mounting views, changing content slots, and registering tray actions. |

Open **Plugins** on Windows, macOS, or Linux and review a local `.tmplugin` file. The verified Quota alerts packages, 0.1.0 and 0.1.1, offer **Add to Settings**. An installed 0.1.0 keeps working. Reviewing 0.1.1 offers **Update**, which keeps the switch and the preferences. Its three preferences stay local and carry over if you remove and add the view again.

On Windows, **Settings → Plugins** can also add the package with **Install from file**. The review shows its icon, author, version and purpose. Choose **Install and enable**, or **Install only** to leave it off. The switch on the card turns Quota alerts on or off, and **More plugin actions → Enable plugins** pauses every plugin without changing its own switch. Both choices are saved. **Settings** opens the preferences, where you can also restore the defaults or uninstall the plugin. **Keep saved plugin data** is on by default. Clear it to reset the preferences and delete the alert history as well.

On Windows, choose low quota, recovery, or both, and where the alerts show. Everything starts off. **Show alerts in Codex Limits** shows a line on the Limits page while it is open, only for the selected Codex profile. A profile that had it on keeps it and gets nothing else. **Show alerts as Windows notifications** is a choice of its own for every provider. The app then looks at the session window of every account in AI Tool Limits, also while its windows are closed. That includes accounts that only another device reads. The alerts use the readings the app has anyway. For Codex and Claude Code they also keep the reading going that the tray uses. No reading or alert leaves the computer. An account whose name is a mail address is called by its number in an alert.

Each window says once that it is low, that it recovered, and that it is full, also after a restart. The next window counts as a new one, and so does one that was full in between. Javis’s plugin warns again whenever a window falls below the threshold after a recovery. If a reading doesn’t say whose it is, as with Claude Code, the app only warns about a low quota, because another account could have caused the rise.

Notifications come from the tray icon, so they need it to be shown, and they respect Do Not Disturb. **Send test notification** shows one without changing anything. Several alerts at once share one notification. Removing the plugin turns them off.

## OpenAI API Credits

On Windows, install the original `.tmplugin` file, 0.1.0 or 0.1.1, with **Install from file**. The package brings no credential and asks nothing by itself. OpenAI then appears under **Settings → AI Tool Limits**. Turn it on there and add an account with the Authorization value and the organization ID from the billing page of the OpenAI Platform. The form says where to find both. It needs a session of the website and refuses an API key.

The app sends the session only to `https://api.openai.com/v1/dashboard/billing/credit_grants`, the address that Javis’s plugin uses. It follows no redirect and uses your proxy setting. The session is encrypted for the current Windows user like the other credentials.

The page shows what is left as a share of the credits you can use now, with the amounts and the dates when they expire. If you also bought credits, or the grants don’t add up to the balance, OpenAI doesn’t say what the whole is, so only the balance is shown. **Balance only** in the settings of the plugin always does that.

As in Javis’s app, these credits stay on this computer. They have no history and don’t go to a Hub. Without the plugin, or while it is off, the app asks nothing and hides OpenAI. **Uninstall** keeps the saved session unless you clear **Keep saved plugin data**. I tested this with generated answers and haven’t checked it with a real account.

## Model Intelligence

On Windows, install the original `.tmplugin` file with **Install from file**. The page opens as a tab of the Dashboard window, after Subscriptions. It ranks models by score and price, compares two of them, finds cheaper alternatives, and keeps a shortlist of up to five models.

Before the plugin is enabled, the app asks two questions. Both are off until you agree, and **Settings** of the plugin changes them later.

- **Look for newer model scores online.** While the page is open, the app reads `https://raw.githubusercontent.com/Javis603/token-monitor/model-data/v1.json` at most once an hour. It uses your proxy setting, follows no redirect, and stops at 1 MiB. The request has nothing about you or your usage. Without it, or when a check fails, the page shows the last saved scores with their date. A failed or odd answer never replaces saved scores or their history.
- **Use my totals by model.** **My models** and the cost estimate need the tokens of each model in the chosen period and devices. The plugin never gets sessions, projects, paths, prompts, credentials, or device names. The totals stay on this computer.

This computer has totals by model for all seven periods. Other devices send them for Today, This Month, and All Time. For Yesterday, This Week, Last 7 Days, and Last 30 Days, the app adds up the models in the daily history of each device. If a device doesn't share its history, or one of those days has no models, the page says that a device hasn't shared them. It shows **Model usage unavailable** when the numbers of a device are missing or don't add up. The app never estimates them.

A disabled plugin removes its tab and stops its checks. **Uninstall** deletes the scores of the package. It keeps the saved scores and their history unless you clear **Keep saved plugin data**.

## Plugins with their own code

If a plugin causes trouble, choose **Restart without plugins** in the tray menu. Every plugin stays installed and keeps its settings, and the next normal start uses them again.

Community plugins that bring their own code don't run, and the package review says so. In Javis a plugin's JavaScript runs inside the app's window, and an optional backend runs in Node. Rust has neither, and adding them would let a package read or send more than you agreed to. The official plugins above are drawn by the app itself. Their package is matched by its content, so a changed or unknown version is refused too.

A Dashboard card and the shared controls are part of that code. The manifest names only the place and the title of a card. Its content comes from a function in the plugin, which builds buttons, tables and charts with the controls Javis hands it. So there is nothing Rust could draw from data alone. None of the official plugins in v0.114.0 has a card.

These parts of the plugin API are left out: Dashboard cards and their order, author styles and skins, and custom tray actions. [Plugin API](https://github.com/Javis603/token-monitor/blob/v0.113.0/docs/plugins/README.md)

```sh
cargo run --locked --example plugin_manifest -- path/to/plugin.tmplugin
```
