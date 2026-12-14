# Plugin compatibility

I used Quota alerts from Javis v0.108.0 to check how an existing plugin fits the Rust app. It has one Settings view, a JavaScript backend, and its own three-field settings schema. The manifest suggests running in the background. Low quota and recovery alerts start off, with the threshold set to 10%. [Quota alerts source](https://github.com/Javis603/token-monitor/tree/v0.108.0/plugins/quota-alerts)

The Rust package check reads format 2 manifests, verifies declared files, and returns the same package and content hashes as Javis. I checked Quota alerts, OpenAI API Credit, and the upstream placement fixture. I also ran the original Quota alerts UI and backend tests with generated data and test notifications. [Package format](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/plugins/package.js) · [Quota alerts tests](https://github.com/Javis603/token-monitor/tree/v0.108.0/tests/plugin-quota-alerts)

| Package | Verified in Rust | Open work |
| --- | --- | --- |
| Quota alerts | Native Settings view on Windows, macOS, and Linux. Low, restored, and full Codex session alerts on Windows. | Background notifications and other verified quota sources. |
| OpenAI API Credit | The package review shows one Settings view, package settings, and one Limits module. | The balance display settings, credentials, and balance retrieval. |
| Placement fixture | The package review shows six declared surfaces and nine targets. | Mounting views, changing content slots, and registering tray actions. |

Open **Plugins** on Windows, macOS, or Linux and review a local `.tmplugin` file. The verified Quota alerts package offers **Add to Settings**. Its three preferences stay local and carry over if you remove and add the view again.

On Windows, turn on **Show alerts in Codex Limits** and choose low quota, recovery, or both. Alerts appear in the Codex Limits page after a refresh with a verified account and a current session window. Removing the view turns delivery off. The same low quota episode stays quiet after a restart. Background notifications and alerts from Claude Code, macOS, and Linux are pending.

The review leaves the existing Settings view and preferences alone when a package needs an adapter. JavaScript views and backends, CSS and skins, and custom tray actions still need host support. [Plugin API](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/plugins/README.md)

```sh
cargo run --locked --example plugin_manifest -- path/to/plugin.tmplugin
```
