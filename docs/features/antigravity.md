# Antigravity sessions

[All features](../README.md#what-gets-counted) · **Where:** Settings → Collection → Antigravity usage · **Systems:** Windows, macOS, Linux

## Summary

The app reads the Antigravity conversation databases on this computer. Some sessions of the editor are in files only the editor itself can read, and an optional switch asks the running editor for them. That switch is off by default.

## Details

### What is counted without the switch

Conversation databases of Antigravity, the IDE, Insiders, backup, ACP and CLI folders under `.gemini`, and those of agents started by Orca and T3 Code. Their titles and turns also show in [Sessions](sessions.md) and [Session details](session-details.md).

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Ask the Antigravity editor for its sessions | On, off | Off |

The card appears only while Antigravity is tracked in [Usage collection](collection.md).

### How the asking works

The bundled scanner asks the running editor on this computer and keeps a copy in its Antigravity cache, inside your Tokscale folder. Nothing goes to the internet. The app looks every five minutes and asks only when the editor's conversation folders changed. While the editor is closed, the wait doubles each time, up to an hour. **Refresh** asks at once.

| Card text | Meaning |
| --- | --- |
| Asking the Antigravity editor for its sessions… | A request is running |
| The sessions of the editor are here. | The last request worked |
| The editor isn't open. The app asks again later. | No editor answered |
| The editor's sessions could not be read. | The request failed, it tries again within an hour |
| The Antigravity editor isn't on this computer. | No editor folder was found |

The editor has no official way to do this, so an update of the editor can end it.

## How it works

```mermaid
flowchart LR
    Editor["Running editor"] --> Sync["tokscale antigravity sync"]
    Sync --> Cache["antigravity-cache/sessions"]
    Dbs["Conversation databases"] --> Scan["Usage scan"]
    Cache --> Scan
    Scan --> Views["Totals"]
    Dbs --> Turns["Titles and turns"]
    Turns --> Sessions["Session list and details"]
```

1. `Settings::sync_tools` polls the sync while the switch is on and Antigravity is tracked.
2. `Sync::poll` compares a stamp of the `conversations` and `brain` folders with the last successful run.
3. `start` runs the scanner in the background with a time budget and reads its output.
4. If the output says no editor was found, the app waits longer before the next try. A crashed run's own lock file is removed.
5. `transcripts/antigravity.rs` reads each conversation database for titles, prompts and replies.

### Code preview

From [`src/windows/antigravity_sync.rs`](../../src/windows/antigravity_sync.rs):

```rust
const LOOK: Duration = Duration::from_secs(5 * 60);
/// The longest wait for an editor that isn't open.
const HOUR: Duration = Duration::from_secs(60 * 60);
```

These set how often the app looks and how far it backs off.

From [`src/windows/antigravity_sync.rs`](../../src/windows/antigravity_sync.rs):

```rust
fn outcome(success: bool, output: &str) -> Outcome {
    match success {
        false => Outcome::Failed,
        _ if output.contains("No Antigravity language-server connections") => Outcome::Closed,
        true => Outcome::Synced,
    }
}
```

This decides whether the editor was closed, the request failed or it worked.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/antigravity_sync.rs`](../../src/windows/antigravity_sync.rs) | Asks the editor on a schedule | `Sync` |
| [`src/transcripts/antigravity.rs`](../../src/transcripts/antigravity.rs) | Reads conversations for titles and turns | `read_turns` |
| [`src/usage/source_paths.rs`](../../src/usage/source_paths.rs) | Where the conversations are | `antigravity_conversations` |

## Limits

- I haven't tried asking a real editor yet.
- The request depends on how the editor works today.

## More

[Usage collection](collection.md), [Sessions](sessions.md), [Session details](session-details.md), [Tool limits](tool-limits.md). Test results: [IDE sources](../WINDOWS_IDE_SOURCES.md).
