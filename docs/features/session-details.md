# Session details

[All features](../README.md#main-window) · **Where:** Sessions, then a row · **Systems:** Windows, macOS, Linux

## Summary

Opening a session shows its prompts and, under each prompt, the replies with their tokens and price. The text comes from the tool's own log on this computer. When the log is missing or only partly readable, the session's totals still show.

## Details

### What is on the page

| Part | What it shows |
| --- | --- |
| Title at the top | Goes back to the list, or to the group it was opened from. Escape does the same |
| Newest or Most tokens | The order of the prompts |
| ID line | The session ID, where it is a usable one |
| Place line | This device, whether the session is **Archived**, latest model and time |
| Session totals | Folded. Tokens in the chosen range and the token categories for all dates |
| Prompts | Each one opens to its replies |

Logs with no captured prompt are grouped under **(session start)**. A prompt that is only a picture shows **[image]** or the number of pictures. Replies name the tools that ran before them where the log says so. Some entries are not replies, for example **Compaction summary** in OpenCode or **Model attempt** for Codex Work tasks with no Codex transcript.

### Prices

| Case | Price shown per reply |
| --- | --- |
| OpenCode, and Pi, OMP or Senpi that recorded a cost | The cost the tool recorded |
| Other tools | The session's estimated cost, shared by tokens |
| Some tokens of the session have no price | The shared price is marked partial |
| Reasonix | None, because it reports one cost for the whole session |

A Claude Code session's total includes its subagents. That part, and any reply that couldn't be read, sits on one line above the replies as **Subagents and other usage**.

### Messages you can see

- **Transcript not found on this machine.** The log is gone or was never here. Sessions from other devices have no replies.
- **Some turn records could not be read.** The log is incomplete.
- A session that takes more than 20 seconds to read, has more than 500,000 replies, or has a compressed log that expands past 512 MiB says it is too long. The app doesn't show a part of it as if it were the whole.
- For usage kept from a deleted log, cost, token categories and replies are unavailable.

### Privacy

Transcripts are only read. Prompts, replies and turns stay on this computer. Titles do too, unless you turn on sharing of session titles for a Hub that allows it, see [Shared data](shared-data.md).

## How it works

```mermaid
flowchart LR
  A["Session row"] --> B["Transcript<br/>path and kind"]
  B --> C["read_turns"]
  C --> D["Turns and prompt groups"]
  D --> E["PromptRows<br/>order and pricing"]
  F["Session totals and cost"] --> E
  E --> G["Detail page"]
```

1. While scanning, the app looks up each session's transcript (`src/transcripts.rs`), and for some tools their title stores.
2. Opening a row calls `read_turns`, which picks a reader for the log's kind: JSON lines, DSH, Reasonix, OpenCode, Antigravity or the CodeBuddy extension.
3. The log is read line by line next to the usage scans. Paths are checked to stay under the tool's own folder.
4. `PromptRows` groups and orders the replies and works out where each price comes from.
5. `SessionView::detail` draws the page.

### Code preview

From [`src/windows/sessions/prompt_rows.rs`](../../src/windows/sessions/prompt_rows.rs):

```rust
        let cost = &session.local_cost;
        let tokens = tokens.max(session.total().into());
        match session.tool {
            Tool::Reasonix => Self::Hidden,
            Tool::OpenCode => Self::Reported,
            tool if tool.uses_pi_transcript()
                && turns.rows.iter().any(|row| row.reported_cost > Some(0.0)) =>
            {
                Self::Reported
            }
            _ if cost.unpriced > 0 && cost.usd <= 0.0 => Self::Unpriced,
            _ => Self::Share {
                per_token: cost.usd / tokens.max(1) as f64,
                partial: cost.unpriced > 0,
            },
        }
```

This decides whether a reply's price is recorded by the tool, shared out of the session's cost, or not shown.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/transcripts.rs`](../../src/transcripts.rs) | Finds transcripts and reads turns | `read_turns` |
| [`src/transcripts/opencode.rs`](../../src/transcripts/opencode.rs) | OpenCode database | `read_turns` |
| [`src/transcripts/antigravity.rs`](../../src/transcripts/antigravity.rs) | Antigravity conversations | `read_turns` |
| [`src/windows/sessions/prompt_rows.rs`](../../src/windows/sessions/prompt_rows.rs) | Prompt groups, order and prices | `ReplyPricing` |
| [`src/windows/sessions.rs`](../../src/windows/sessions.rs) | The detail page | `session_totals_summary` |
| [`src/windows/detail_tokens.rs`](../../src/windows/detail_tokens.rs) | Short or exact token numbers | `Mode` |

## Limits

- Antigravity sessions open only when their conversation is stored on this computer.
- Replies of sessions that ran on other devices can't be read.
- A transcript line over 16 MiB stops the details from loading.
- Compressed Codex and Claude Code logs open once the uncompressed log is gone, but give no live state.

## More

[Sessions](sessions.md) · [Model pricing](model-pricing.md) · [Shared data](shared-data.md) · Test results: [Session details](../WINDOWS_SESSION_DETAILS.md)
