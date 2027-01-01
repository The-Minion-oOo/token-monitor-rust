# Limits

[All features](../README.md#main-window) · **Where:** the Limits view of the main window · **Systems:** Windows, macOS, Linux

## Summary

Limits shows what is left of each provider's quota, credits or balance, and when it resets. Only providers that are turned on appear. How and how often a reading is taken is on the [Limit checks](limit-checks.md) page.

## Details

### The page

Each provider has a block with its name, plan and meters. With several accounts, each has its own part under the provider. A meter that counts money, credits or tokens also shows the amount. A subscription or top-up bound to an account adds its price and next charge to the block.

| You see | Meaning |
| --- | --- |
| A percentage and a countdown | What is left (or used) of a window and when it resets |
| **Updated** with a time | The age of the reading |
| **Stale** with a time | The last reading is older than its expiry, or the last check didn't succeed |
| **Not signed in**, **Sign in again**, **Usage API limited**, **Unavailable**, **Keyring locked** | Why there is no reading |
| A count of **resets** | Saved resets on the account, with how long they last |

A refresh button appears beside an account when you point at it. The footer's Refresh checks every provider that is on. Accounts of another computer can't be refreshed from here; that computer has to do it. Codex and the Antigravity CLI accounts can also be switched from the page, see [Codex accounts](codex-accounts.md).

### Where else the readings appear

Home has a compact panel, and the Dashboard, tray, floating bubble and Edge Dock use the same readings. Home has its own display options, see [Home](home.md).

### Settings

**Settings → AI Tool Limits** turns providers on, adds accounts and sets their order. The display options on that page:

| Setting | Choices | Default |
| --- | --- | --- |
| Refresh | 1, 2, 5, 15, 30 min, Adaptive | 5 min |
| Show Source | On, off | Off |
| Mask account emails | On, off | Off |
| Bars show | Remaining, Used | Remaining |
| History card | On hover, On click, Off | On hover |

The Codex provider also has an optional **Reset forecast** from codex-resets.com, off by default. While on, it asks that site; the request carries no account or usage details.

### History

Pointing at or clicking a meter (see History card) opens its saved history. See [Limit history](limit-history.md).

### What is saved and sent

Choices are saved in the app's data folder. Saved keys are never shown again. A Hub gets readings only when this computer hosts it or shares usage there, without sign-in details, see [Shared data](shared-data.md).

## How it works

```mermaid
flowchart LR
  A["Codex and Claude Code readers"] --> C["Account list"]
  B["Other provider checks"] --> C
  D["Readings of Hub devices"] --> C
  E["Provider order and switches"] --> C
  C --> F["Limits page"]
  C --> G["Home, Dashboard, tray, dock"]
```

1. The checks give states with quotas. `limits_view::ordered_accounts` turns them into one `Account` per sign-in, in the saved order.
2. `TrayApp::limits_page` draws the page with `page`, which groups the accounts by provider.
3. Each block draws its windows, and `history::attach` adds the history card.
4. The provider catalog, including names and check kinds, is `CATALOG` in `src/windows/limit_providers.rs`.

### Code preview

From [`src/windows/limits_view.rs`](../../src/windows/limits_view.rs):

```rust
fn is_stale(account: &Account) -> bool {
    account
        .quota
        .as_ref()
        .is_some_and(|quota| account.status != Status::Ready || Utc::now() >= quota.expires())
}
```

A reading is marked stale when the account's last check wasn't successful or the reading has expired.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/limits_view.rs`](../../src/windows/limits_view.rs) | Accounts and the page | `page` |
| [`src/windows/limits_view/list.rs`](../../src/windows/limits_view/list.rs) | Settings list of providers and accounts | `List` |
| [`src/windows/limits_view/history.rs`](../../src/windows/limits_view/history.rs) | History card | `attach` |
| [`src/windows/limits_view/refresh.rs`](../../src/windows/limits_view/refresh.rs) | Per-account refresh button | `button` |
| [`src/windows/limit_providers.rs`](../../src/windows/limit_providers.rs) | Provider catalog and order | `CATALOG` |
| [`src/windows/limit_settings.rs`](../../src/windows/limit_settings.rs) | Refresh and display choices | `Settings` |

## Limits

- Providers answer differently, so a plan, reset time or amount can be missing.
- Without a reset time or a known window length there is no pace mark on Home and the Dashboard.
- Some provider checks haven't been tried with a real account.

## More

[Limit checks](limit-checks.md) · [Codex accounts](codex-accounts.md) · [Claude limits](claude-limits.md) · [Tool limits](tool-limits.md) · [Limit history](limit-history.md) · [Subscriptions](subscriptions.md) · Test results: [Codex limits](../WINDOWS_CODEX_LIMITS.md), [Tool quotas](../WINDOWS_TOOL_QUOTAS.md)
