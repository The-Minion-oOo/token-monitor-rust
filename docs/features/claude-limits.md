# Claude limits

[All features](../README.md#limits-and-accounts) · **Where:** Settings → AI Tool Limits → Claude · **Systems:** Windows, macOS, Linux

## Summary

Claude limits come from Claude Code on this computer, from its status line, or from a claude.ai account that you add with its session key. The first two need no key in this app. When both Claude Code sources have a reading, the newer one is shown.

## Details

### Asking Claude Code

The switch **Ask Claude Code for its limits** runs Claude Code's own usage command at each refresh, without a conversation. It needs Claude Code 2.1.178 or later. The command runs with tools and hooks turned off, in an empty folder of the app. It gives the limit windows and, when Claude Code says it, the plan name. It does not name the account.

If Claude Code is signed out, **Sign in with Claude Code** runs its sign-in. It opens your browser. Claude Code keeps the sign-in, and this app never sees it.

### The status line

The other source is Claude Code's status line. Set this as its command:

```text
token-monitor-rust --claude-statusline
```

After each reply Claude Code passes its rate limits to the command. The app writes them to `token-monitor-rust-limits.json` in the Claude configuration folder and prints a short line with what is left of the 5 hour and 7 day windows. An update without limits keeps the last reading and its time.

### claude.ai accounts

**+ Add Claude account** takes the `sessionKey` cookie of claude.ai. It starts with `sk-ant-`. API keys and access tokens are refused. The key is encrypted on this computer and sent only to claude.ai.

The app reads the organizations of the account and their usage, prepaid balance and saved resets. An **Organization** name or ID narrows it to one. Without it, every organization of the sign-in is shown. If claude.ai sends a new session key, the app keeps that one.

| Source | Needs | Names the account |
| --- | --- | --- |
| Usage command | Claude Code 2.1.178 or later, signed in | No |
| Status line | The status line command set up | No |
| claude.ai | A pasted session key | Yes |

A claude.ai account that is the same as the one Claude Code is signed in to is merged with it.

## How it works

```mermaid
flowchart LR
  A["Refresh is due"] --> B["read in claude.rs"]
  B --> C["Status line file"]
  C -->|"recent enough"| F["Newest reading"]
  C -->|"old or missing"| D["Claude Code usage command"]
  D --> F
  E["claude.ai session key"] --> G["Web check"]
  G --> F
```

1. `read` in `claude.rs` first opens the status line file.
2. If that reading is older than the refresh interval, or five minutes if that is shorter, Claude Code is asked.
3. `command.rs` beside it checks the version, then the sign-in, then runs the usage command, and reads the printed text.
4. claude.ai accounts are checked apart, by the web check in `tool_limits/web`.
5. The [Dashboard](dashboard.md) also watches the status line file so it updates without a check.

### Code preview

From [`src/windows/codex_limits/claude.rs`](../../src/windows/codex_limits/claude.rs):

```rust
let saved = status_line(home);
let recent = |saved: &Snapshot| {
    let age = (Utc::now() - saved.checked).to_std();
    !saved.windows.is_empty() && age.is_ok_and(|age| age < recent)
};
let command = command.filter(|_| !saved.as_ref().is_ok_and(recent));
```

Claude Code is only started when the status line has nothing recent.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/codex_limits/claude.rs`](../../src/windows/codex_limits/claude.rs) | Status line file and choice of source | `Reading` |
| [`src/windows/tool_limits/web/claude.rs`](../../src/windows/tool_limits/web/claude.rs) | claude.ai accounts | `resets` |
| [`src/windows/codex_limits/claude/command.rs`](../../src/windows/codex_limits/claude/command.rs) | Runs the usage command and reads its answer | `Command` |
| [`src/windows/codex_limits/claude/sign_in.rs`](../../src/windows/codex_limits/claude/sign_in.rs) | The sign-in through Claude Code | `SignIn` |
| [`src/windows/dashboard_limits/claude_source.rs`](../../src/windows/dashboard_limits/claude_source.rs) | Watches the file for the Dashboard | `Source` |

## Limits

- Status line readings only change after Claude Code replies.
- Percentages are hidden after their window has reset.
- Command readings carry no account, and with current versions the limit history stays empty, see [issue 671](https://github.com/The-Minion-oOo/token-monitor-rust/issues/671).
- A claude.ai session key expires. The account then asks for a new one.

## More

- [Limit checks](limit-checks.md)
- [Limit history](limit-history.md)
- [Limits page](limits.md)
- [Claude limits on Windows](../WINDOWS_CLAUDE_LIMITS.md)
