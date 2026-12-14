# Plugin compatibility

I used Quota alerts from Javis v0.108.0 to check how an existing plugin fits the Rust app. It has one Settings view, a JavaScript backend, and its own three-field settings schema. The manifest suggests running in the background. Low quota and recovery alerts start off, with the threshold set to 10%. [Quota alerts source](https://github.com/Javis603/token-monitor/tree/v0.108.0/plugins/quota-alerts)

The Rust package check reads format 2 manifests, verifies declared files, and returns the same package and content hashes as Javis. I checked Quota alerts, OpenAI API Credit, and the upstream placement fixture. I also ran the original Quota alerts UI and backend tests with generated data and test notifications. [Package format](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/plugins/package.js) · [Quota alerts tests](https://github.com/Javis603/token-monitor/tree/v0.108.0/tests/plugin-quota-alerts)

| Package | What carries over | What needs an adapter |
| --- | --- | --- |
| Quota alerts | Name, Settings placement, preferences, and Windows Codex session alerts | Background notifications and other verified quota sources |
| OpenAI API Credit | Manifest settings and the Limits declaration | The credential setup and balance check |
| Placement fixture | Surface names and replacement declarations | The renderer and host-specific content slots |

Open **Plugins** on Windows, macOS, or Linux and review a local `.tmplugin` file. The verified Quota alerts package offers **Add to Settings**. Its three preferences stay local and carry over if you remove and add the view again.

On Windows, turn on **Show alerts in Codex Limits** and choose low quota, recovery, or both. Alerts appear in the Codex Limits page after a refresh with a verified account and a current session window. Removing the view turns delivery off. The same low quota episode stays quiet after a restart. Background notifications and alerts from Claude Code, macOS, and Linux are pending.

Other packages show their declared placements. Existing JavaScript views, styles, and backends require a separate compatibility host. [Plugin API](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/plugins/README.md)

```sh
cargo run --locked --example plugin_manifest -- path/to/plugin.tmplugin
```
