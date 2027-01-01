# Tool limits

[All features](../README.md#limits-and-accounts) · **Where:** Settings → AI Tool Limits · **Systems:** Windows, macOS, Linux

## Summary

Besides Codex and Claude, the app reads quotas and balances from many other tools and services. Each one is switched on separately and signs in through the tool's own program, its sign-in on this computer, or a key or cookie that you paste. A new installation turns on the tools it finds.

## Details

### The provider list

Settings shows **Enabled** and **Disabled** providers. You can switch each one, reorder them, hide usage items, and rename, pause or remove accounts. An off provider that another device on your Hub reads shows **Readings available**.

A saved account comes before a sign-in found on the computer. For Kiro, Cursor and MiniMax, **Use its sign-in on this computer** is a switch of its own.

### How each provider signs in

"Program" means the app runs the installed tool. "Found here" means it reads a key or sign-in that the tool or your environment already has. "Pasted" means you paste it.

| Provider | Sign-in |
| --- | --- |
| Claude | Claude Code, or pasted claude.ai cookie |
| Codex | Codex program |
| OpenCode | Found here, pasted key or console cookie, local database |
| Hermes | Found here |
| Cursor | Cursor app session found here, or pasted cookie |
| Antigravity | Program (`agy`), also several Google accounts |
| Cline | Found here, or pasted key |
| Factory Droid | Found here, or pasted key |
| Kimi | Found here, pasted key, token or cookie |
| Grok | Program (`grok`), or pasted token |
| GitHub Copilot | Found here, or pasted token |
| Zed, Command Code, Devin, Gemini, Hark, Manus | Pasted web value |
| Xiaomi MiMo | Pasted API key, plan key or console cookie |
| Muse | Program (`muse`), or pasted cookie |
| GLM, GLM Team | Found here, or pasted key |
| Kiro | Program (`kiro-cli`), or pasted usage report |
| WorkBuddy | Found here, or pasted token |
| Qoder | Pasted cookie |
| DeepSeek | Found here, pasted key or web value |
| Minimax | Found here, or pasted key |
| Mistral, Notion AI, StepFun, OpenDesign | Pasted cookie or token |
| TypeSafe | Pasted billing report |
| OpenRouter, Vercel | Found here, or pasted key |
| Volcengine | Program (`arkcli`) |
| Ollama | Found here, pasted key or cookie |
| Trae CN | Pasted token or cookie |
| Alibaba Cloud | Program (`bl`) |
| Third-party APIs | Pasted New API, Sub2API or custom balance details |
| OpenAI | Pasted billing page session, only with the [OpenAI API Credits plugin](plugins.md) |

### Requirements for the programs

Antigravity needs `agy` 1.5.22 or later, Grok 2.0.0 or later and Muse 1.4.13 or later. The team plan of Alibaba Cloud needs `bl` 2.22.0 or later.

### Pasted reports and extra requests

A Kiro usage report or TypeSafe billing report is read on this computer and only the reading is kept, in memory. Some switches send more requests and start off: **Read credit balance and spending** (Cline), **Check cash balance** (Z.ai), **Fetch spending history** (New API, Sub2API) and **Renew expired sign-ins** (StepFun).

### Several Antigravity accounts

Each added Google account signs in through `agy` in its own folder, with five minutes to finish. You can switch which account the program uses, and the previous one is kept.

### What leaves the computer

A key or cookie goes only to the host shown under its field. Sign-in files of other tools are only read.

## How it works

```mermaid
flowchart LR
  A["CATALOG of providers"] --> B["Enabled providers"]
  B --> C["One check per saved account"]
  B --> D["Installed program"]
  B --> E["Sign-in found on this computer"]
  C --> F["Provider host"]
  D --> F
  E --> F
  F --> G["Reading with source name"]
```

1. `CATALOG` in `limit_providers.rs` lists every provider and its adapters.
2. For each enabled one, saved accounts come first, then the program, then a local sign-in.
3. `Source` in `tool_limits.rs` says how each adapter reads: which command or which host.
4. `sign_in.rs` finds keys in environment variables and tool files.
5. `web.rs` handles cookies and web tokens.

### Code preview

From [`src/windows/tool_limits.rs`](../../src/windows/tool_limits.rs):

```rust
/// Where a reading of this check comes from.
pub(super) fn source_name(id: &str) -> &'static str {
    match Provider::find(id).map(|provider| provider.source) {
        Some(Source::Copilot | Source::Hermes | Source::MiniMaxCode(_)) => "OAuth",
        Some(Source::KiroReport | Source::TypeSafeReport | Source::OpenCodeLocal) | None => "Local",
        Some(source) if source.local_command().is_some() => "CLI",
        Some(Source::Web(_)) => "Web",
        Some(_) => "API",
    }
}
```

This is the label **Show Source** puts beside a reading.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/limit_providers.rs`](../../src/windows/limit_providers.rs) | Provider list, order and switches | `Saved` |
| [`src/windows/tool_limits.rs`](../../src/windows/tool_limits.rs) | Sources, hosts and commands | `Source` |
| [`src/windows/tool_limits/sign_in.rs`](../../src/windows/tool_limits/sign_in.rs) | Sign-ins found on the computer | `variables` |
| [`src/windows/tool_limits/web.rs`](../../src/windows/tool_limits/web.rs) | Cookie and web token checks | `input_label` |
| [`src/windows/agy_accounts.rs`](../../src/windows/agy_accounts.rs) | Several Antigravity accounts | `Homes` |

## Limits

- The app cannot renew a cookie copied from a browser. It asks for a new one when it ends.
- Web checks depend on pages that a provider can change without notice.
- Program checks only work where the program is installed.

## More

- [Limit checks](limit-checks.md)
- [Antigravity](antigravity.md), [Cursor](cursor.md)
- [Tool quotas](../WINDOWS_TOOL_QUOTAS.md), [web quotas](../WINDOWS_WEB_QUOTAS.md), [cloud quotas](../WINDOWS_CLOUD_QUOTAS.md)
- [Coding plan quotas](../WINDOWS_CODING_PLAN_QUOTAS.md), [ClinePass quotas](../WINDOWS_CLINEPASS_QUOTAS.md)
