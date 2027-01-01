# Sessions

[All features](../README.md#main-window) · **Where:** the Sessions view of the main window · **Systems:** Windows, macOS, Linux

## Summary

Sessions lists every coding session the app can still read, with its tokens, calls and estimated cost for the selected date range. It marks the ones that are running or waiting for you and can be searched, sorted and filtered by tool. History is read when you open the view.

## Details

### The list

Each row shows the title, the latest model, how many other models were used, the reasoning effort, the time, calls, cache hits and output speed. A session without a title takes its tool and model as its name. Selecting a row opens [Session details](session-details.md).

Subagents share a row with the session that started them. Codex's automatic reviews and Grok Bot activity have a row each. Open such a row to see the sessions inside it.

### Controls

| Control | What it does |
| --- | --- |
| Date buttons | Only sessions used in that range, with that range's tokens, calls and cost. The range is shared with the other views |
| Newest, Most tokens | Changes the order |
| Search sessions | Matches every word, in any case, against title, project, model, session ID and local date |
| Tool filter at the bottom | One tool only, with its subtotal, share and cost above the list |

Escape clears the search, and Escape on an empty search field goes back to the search button. Reasonix sessions are placed by their last activity and keep their whole total.

### Running and waiting

- A mark on the tool icon shows running or waiting. A Claude session also counts as running while a subagent works in the background.
- For a tool whose log doesn't say when a turn ends, a session counts as running for ten minutes after its last use. Grok Bot sessions never do.
- A context meter shows how full the context window is while the session is active, where the tool's log allows it. Its color changes when 30% is left and again at 10%.
- **Cache 5m** means Claude's prompt cache lasts about five more minutes. Claude Code doesn't save its window size, so the app assumes the usual size for the model.

### Settings

The two options are under **Settings → Main**, in the Sessions row of the view list.

| Setting | Choices | Default |
| --- | --- | --- |
| Show session titles | On, off | On |
| Context gauge shows | Used, Remaining | Used |

Turning titles off removes them from Home, Sessions, the Dashboard and search. This computer also stops sending titles to a Hub and doesn't show the ones that others share. Titles a Hub already received stay there until you remove them. If the saved choice can't be read, titles stay hidden and the app tries again.

### What is read, saved and sent

The logs of the tools are read on this computer, including archived ones. Deleted sessions the app saved earlier are listed and marked **Archived**. The search index stays in memory. The title choice is kept in `session-display.json`. A Hub receives this computer's sessions only after you turn that on, see [Shared data](shared-data.md).

### When something goes wrong

The view says **Reading session history…** or **Refreshing session history…** while it works. If a refresh fails, the last good results stay with an error. A scan stops after two minutes, or five for all dates, or when the scanner's report passes 280 MiB.

## How it works

```mermaid
flowchart LR
  A["Tool logs and archive"] --> B["Scanner report<br/>client, session, model"]
  B --> C["SessionIndex<br/>session_history.rs"]
  D["Transcript ends<br/>session_activity.rs"] --> E["Live state and context"]
  C --> F["SessionView<br/>sessions.rs"]
  E --> F
  G["Hub sessions of other devices"] --> F
```

1. Opening the view asks the collector for session history. One scan covers every date range.
2. `SessionIndex` holds the rows. `SessionIndex::search` filters by words, tool and range.
3. Live state and context size come from the end of each transcript (`src/session_activity.rs`) and from the running sessions that Home also shows (`src/usage/home_sessions.rs`).
4. `SessionView::results_ui` draws the list, groups and details.

### Code preview

From [`src/session_history.rs`](../../src/session_history.rs):

```rust
        let query = query.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
```

Search is split into words, and every word has to match somewhere.

From [`src/windows/sessions.rs`](../../src/windows/sessions.rs):

```rust
pub(super) fn context_color(left: u8, palette: Palette) -> Option<egui::Color32> {
    match left {
        0..=10 => Some(palette.warning),
        11..=30 => Some(palette.caution()),
        _ => None,
    }
}
```

The meter's color depends on what is left, whichever way the number is shown.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/session_history.rs`](../../src/session_history.rs) | Index, date ranges, groups and search | `SessionRange` |
| [`src/session_activity.rs`](../../src/session_activity.rs) | Running, waiting, context and cache from transcripts | `State` |
| [`src/usage/home_sessions.rs`](../../src/usage/home_sessions.rs) | Recent and live sessions | `HOME_MAX_ROWS` |
| [`src/windows/sessions.rs`](../../src/windows/sessions.rs) | List, filters, groups and details | `results_ui` |
| [`src/windows/session_settings.rs`](../../src/windows/session_settings.rs) | Titles and gauge direction | `Settings` |
| [`src/windows/search_field.rs`](../../src/windows/search_field.rs) | The shared search field | `SearchField` |

## Limits

- After midnight the ranges stay on the previous day until the next scan finishes.
- The token breakdown of an opened session covers the whole session, not only the range.
- Context meters exist only for tools whose logs give the size.

## More

[Session details](session-details.md) · [Projects](projects.md) · [Home](home.md) · [Dashboard](dashboard.md) · Test results: [Sessions](../WINDOWS_SESSIONS.md)
