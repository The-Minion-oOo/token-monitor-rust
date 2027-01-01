# Updates and support

[All features](../README.md#settings) · **Where:** Settings → General · **Systems:** Windows, macOS, Linux

## Summary

The app can tell you when a new release is out, and can make a report that helps with a problem. Automatic update checks are off until you turn them on, and the app never downloads or installs anything by itself.

## Details

### App updates

**Check for updates** asks GitHub for the list of releases once. With automatic checks on, the first check is about 15 seconds after start and then every two hours. No usage or settings are sent.

| Setting | Choices | Default |
| --- | --- | --- |
| Check for updates automatically | On, Off | Off |
| Release channel | Stable, Preview | Stable, or Preview on a preview version |

When a newer version exists, a button appears in the footer. It lists the notes of the releases since yours, in your language where the release has them, otherwise in English. **Dismiss this version** hides it until there is a newer one. **View full release** opens the release page.

Choices are saved in `update-checks.json` and `release-channel.json`.

### Advanced

The **Advanced** card holds the proxy, the installed scanner version with **Check again**, **Open profile folder** and **Replay setup**.

### About and reporting a problem

The bottom of General shows the version and license, a star button, and **Report issue**, which opens the issue form on GitHub in your browser.

**Diagnostics** makes a text report on request. **Generate report**, then read the preview and use **Copy report**. Nothing is sent by the app.

| In the report | Left out |
| --- | --- |
| App, scanner and system versions | Credentials and accounts |
| Collection, Hub and limit states | Conversations |
| Which tools have data | Full paths |
| Memory and processor use | Raw error messages |

Errors appear as short codes.

## How it works

```mermaid
flowchart LR
  A["Timer or button"] --> B["Release list from GitHub"]
  B --> C["Keep newer releases in the channel"]
  C --> D["Footer button and notes"]
  E["Generate report"] --> F["Measure system and app state"]
  F --> G["Text preview"]
  G --> H["Copy to clipboard"]
```

1. `Settings` in `release_check.rs` owns the timer and choices.
2. `lookup` reads up to eight pages of releases, and `since` keeps those newer than yours.
3. `notes.rs` picks the notes for your language.
4. `Panel` in `support_report.rs` measures on a background thread, then builds the report from app state.
5. Error messages pass through `failure`, which turns them into codes.

### Code preview

From [`src/windows/release_check.rs`](../../src/windows/release_check.rs):

```rust
/// The newest release, and before it every other one that is newer than `installed`.
fn since(mut found: Vec<Release>, installed: &Version) -> Vec<Release> {
    found.sort_by(|a, b| b.version.cmp_precedence(&a.version));
    found.dedup_by(|a, b| a.version == b.version);
    let newer = |release: &&Release| release.version.cmp_precedence(installed).is_gt();
    let newer = found.iter().take_while(newer).count();
    // One more than are shown, to know whether there are others.
    found.truncate(newer.clamp(1, SHOWN + 1));
    found
}
```

Only releases newer than the installed one are listed, plus the newest one when you are up to date.

From [`src/windows/support_report.rs`](../../src/windows/support_report.rs):

```rust
/// Names a collection error. The message itself stays out of the report.
fn failure(message: &str) -> &'static str {
    [
        ("Could not start Tokscale", "scanner-start-failed"),
        ("scanner could not finish", "scanner-failed"),
        ("scanner stopped", "scanner-stopped"),
        ("interrupted", "scan-interrupted"),
        ("unreadable", "scanner-report-unreadable"),
        ("did not return", "scanner-report-incomplete"),
        ("missing", "scanner-report-incomplete"),
        ("too large", "scanner-report-too-large"),
        ("time zone", "time-zone-unavailable"),
        ("changed while the scanner", "sources-changed"),
        ("Could not save", "archive-write-failed"),
        ("could not be saved", "archive-write-failed"),
    ]
    .into_iter()
    .find(|(part, _)| message.contains(part))
    .map_or("other", |(_, code)| code)
}
```

The report names the kind of failure and never copies the message.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/release_check.rs`](../../src/windows/release_check.rs) | Update checks and notice | `Settings` |
| [`src/windows/release_check/notes.rs`](../../src/windows/release_check/notes.rs) | Release notes per language | `read` |
| [`src/windows/support_report.rs`](../../src/windows/support_report.rs) | Diagnostic report | `Panel` |
| [`src/windows/advanced_settings.rs`](../../src/windows/advanced_settings.rs) | Scanner version and profile folder | `version` |
| [`src/windows/settings.rs`](../../src/windows/settings.rs) | General page and About | `about_ui` |

## Limits

- No automatic download or installation.
- Update checks follow the system proxy only, not the proxy saved in the app.
- GitHub can limit requests; the app then says to try later.
- The report is not attached to an issue for you.

## More

- [First setup](first-setup.md)
- [Network proxy](network-proxy.md)
- [Desktop guide](../DESKTOP_GUIDE.md)
