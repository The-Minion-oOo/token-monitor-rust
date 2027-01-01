# Cursor usage

[All features](../README.md#what-gets-counted) · **Where:** Settings → Collection → Cursor usage · **Systems:** Windows, macOS, Linux

## Summary

Cursor usage (IDE, CLI and Grok Bot) comes from export files on this computer or from a sync with Cursor. Only the chosen source counts, so nothing is counted twice. The sync is off until you turn it on.

## Details

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Usage source | Account exports, Sync with Cursor | Account exports |
| Ask Cursor for usage (with Sync with Cursor) | On, off | Off |

### Account exports

The app reads export files in `~/.config/tokscale/cursor-cache/`, or in the `cursor-cache` folder of `TOKSCALE_CONFIG_DIR` if you set it. Hover over **Cursor account exports** under Extra sources to see the folder in use. Nothing is sent to Cursor. If a second set of exports turns up in the app's own cache, Cursor collection pauses and says that it found more than one export folder.

### Sync with Cursor

The sync uses the session token saved for Cursor under [AI Tool Limits](limits.md). A session token gives access to your whole Cursor account, not only to usage. Checking Cursor's limits does not turn the sync on.

- **What is sent:** while the switch is on, the bundled scanner sends the token to Cursor and asks for billing usage since October 1, 2026, and for the older usage list until Cursor has the newer one. It uses the app's proxy settings.
- **How often:** at most once an hour per account, also across restarts. After failures the wait doubles, up to 24 hours. **Refresh** and a new token ask at once. A refused token is not sent again until you save a new one.
- **Where the token is:** stored encrypted. For the length of a sync it is written to a temporary folder that only your account can open, then deleted. The next start removes leftovers.

### Status

| Status | Meaning |
| --- | --- |
| Synced | The last sync brought everything |
| Partly synced | Some usage is still missing, what came counts |
| Cursor refused the session token | Save a new one |
| The session token doesn't name its account | Copy the whole cookie again |
| The last sync failed | It will try later, with growing pauses |

**Delete synced usage** removes the synced files and turns the sync off. Days already in the [history](history.md) stay on this computer without counting until you use **Clear retained data**. Removing a token keeps the synced usage.

## How it works

```mermaid
flowchart LR
    Token["Saved session token"] --> Sync["cursor_sync"]
    Sync --> Home["Private temporary home"]
    Home --> Scanner["tokscale cursor sync"]
    Scanner --> Cursor["Cursor servers"]
    Scanner --> File["usage.account file<br/>in cursor-sync folder"]
    Exports["Export files"] --> Scan["Usage scan"]
    File --> Scan
    Scan --> Views["Totals"]
```

1. `Settings::sync_cursor` runs the sync only when the source is Sync with Cursor, the switch is on and Cursor is tracked.
2. `Sync::poll` picks the accounts that are due and `Job::run` handles them one after the other.
3. The scanner runs with an empty environment apart from system and proxy variables, and with the private folder as its home.
4. The returned file is checked to belong to the same account and then renamed into the synced folder.
5. A normal scan reads the chosen Cursor folder. `configure_cursor` makes it the only one the scanner reads.

### Code preview

From [`src/windows/cursor_sync.rs`](../../src/windows/cursor_sync.rs):

```rust
/// Only the sign-in in the private home, never the one of Cursor's own programs.
const ARGUMENTS: [&str; 6] = [
    "cursor",
    "sync",
    "--json",
    "--stored-only",
    "--billing-since",
    "2026-10-01",
];
```

The scanner may only use the token the app puts there, and asks for billing usage from that date.

From [`src/windows/cursor_sync.rs`](../../src/windows/cursor_sync.rs):

```rust
/// One hour after a success, then two, four, eight and so on up to a day.
fn pause(failures: u32) -> TimeDelta {
    let hours = 1_u32.checked_shl(failures.min(31)).unwrap_or(u32::MAX);
    TimeDelta::hours(hours.min(LONGEST_PAUSE).into())
}
```

This sets the wait between two syncs of one account.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/cursor_sync.rs`](../../src/windows/cursor_sync.rs) | The sync, its schedule and its status | `Sync` |
| [`src/windows/collection_settings.rs`](../../src/windows/collection_settings.rs) | Source choice and folders | `configure_cursor` |
| [`src/usage/source_paths.rs`](../../src/usage/source_paths.rs) | Finds a second set of exports | `has_cursor_exports` |

## Limits

- There is no sign-in through a browser. You copy the session token yourself.
- I haven't tried the sync with a real account yet. The tests use a stand-in scanner.

## More

[Usage collection](collection.md), [Limits](limits.md), [Tool limits](tool-limits.md), [Network proxy](network-proxy.md). Test results: [Cursor exports](../WINDOWS_CURSOR_EXPORTS.md).
