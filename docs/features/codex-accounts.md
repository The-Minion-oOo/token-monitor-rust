# Codex accounts

[All features](../README.md#limits-and-accounts) · **Where:** Settings → AI Tool Limits → Codex · **Systems:** Windows, macOS, Linux

## Summary

Codex limits are read through the Codex program that is already installed, using its sign-in. You can keep several accounts, show their limits side by side, and switch which one Codex itself uses. After a switch, restart Codex if it is open.

## Details

### Reading the limits

The app starts Codex's own app server and asks it for the rate limits and the account. It gets the limit windows, the plan, credits and any saved resets. A reading takes at most 15 seconds and is considered current for at least five minutes.

While Codex is signed out, the app looks once a minute at whether Codex has written its sign-in file, and reads as soon as it has.

A new installation checks Codex in the background. A profile from an older version asks Codex only while the Limits page is open, until background checks are turned on.

### Several accounts

The section is titled **Codex accounts** and holds up to 16 profiles. A profile is a Codex folder with its own sign-in.

| Action | What it does |
| --- | --- |
| Limits profile | Chooses the account whose limits are shown |
| Also show | Adds another profile's limits beside it |
| Add Codex account | Runs the sign-in of the installed Codex in a new folder of this app |
| Add an existing Codex profile | Registers a Codex folder on a local drive |
| Remove | Asks first, signs out, and deletes only a folder that the app created |

The sign-in has ten minutes to finish. **Open sign-in page** and **Copy link** are offered while it waits. Your own Codex sign-in stays as it is.

### Switching the account Codex uses

**Switch**, or **Use {profile} in Codex** in Settings, makes Codex on this computer use that account. The one it used before stays in the list. The tray menu and the Edge Dock card can switch too.

A switch is refused when:

- Codex keeps its sign-in in the system password store instead of a file.
- Codex uses an API key.
- The current sign-in cannot be read, or cannot be kept first.
- The chosen account has no sign-in that Codex can use.

### What is saved

Profiles are listed in `codex-quota-profiles.json`, and a proxy for these checks in `codex-proxy.json`. Sign-ins stay in Codex folders, in the format Codex uses.

## How it works

```mermaid
sequenceDiagram
  participant P as "Limits page"
  participant L as "Limits"
  participant R as "rpc"
  participant C as "Codex app server"
  P->>L: "refresh when due"
  L->>R: "read the profile folder"
  R->>C: "initialize"
  R->>C: "read rate limits and account"
  C-->>R: "windows, plan, credits"
  R-->>L: "Snapshot"
  L-->>P: "bars and account name"
```

1. `Limits` in `codex_limits.rs` starts a read when one is due.
2. `account_switch::read` picks the folder to ask. If Codex itself uses the same account, its own folder is asked.
3. `rpc::read` runs the app server and turns the answer into a `Snapshot`. It does not ask Codex to renew the token.
4. A switch runs `account_switch::run`, which keeps the account in use before it writes the new one.

### Code preview

From [`src/windows/codex_limits/account_switch.rs`](../../src/windows/codex_limits/account_switch.rs):

```rust
/// Reads the limits of the account in `home`. With `codex`, the folder of Codex itself, they
/// come from there while Codex uses the same account.
pub(super) fn read(
    home: &Path,
    codex: Option<&Path>,
    cancelled: &AtomicBool,
    route: Option<&proxy::Route>,
) -> Result<rpc::Snapshot, rpc::Error> {
    let _checks = SIGN_INS.read().unwrap_or_else(PoisonError::into_inner);
    let codex = codex.filter(|codex| in_use(home, codex));
    rpc::read(codex.unwrap_or(home), cancelled, route)
}
```

The account that Codex is using is always read from Codex's own folder, so one sign-in is not refreshed in two places.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/codex_limits.rs`](../../src/windows/codex_limits.rs) | When Codex and Claude are read | `Limits` |
| [`src/windows/codex_limits/rpc.rs`](../../src/windows/codex_limits/rpc.rs) | Talks to the Codex app server | `Snapshot` |
| [`src/windows/codex_limits/accounts.rs`](../../src/windows/codex_limits/accounts.rs) | Profile list and its settings | `MAX_PROFILES` |
| [`src/windows/codex_limits/login.rs`](../../src/windows/codex_limits/login.rs) | Adds an account through Codex's sign-in | `Login` |
| [`src/windows/codex_limits/removal.rs`](../../src/windows/codex_limits/removal.rs) | Signs out and removes an added account | `Removal` |
| [`src/windows/codex_limits/account_switch.rs`](../../src/windows/codex_limits/account_switch.rs) | Switches the account Codex uses | `Switch` |

## Limits

- Codex has to be installed. The app does not sign in to OpenAI by itself.
- Accounts whose sign-in is in the system password store cannot be switched here.
- An open Codex keeps its old account until it is restarted.
- With current Codex versions the limit history stays empty, see [issue 671](https://github.com/The-Minion-oOo/token-monitor-rust/issues/671).

## More

- [Limit checks](limit-checks.md)
- [Limit history](limit-history.md)
- [Network proxy](network-proxy.md)
- [ChatGPT tasks](chatgpt-tasks.md)
- [Codex limits on Windows](../WINDOWS_CODEX_LIMITS.md)
- [Codex profiles on Windows](../WINDOWS_CODEX_PROFILES.md)
