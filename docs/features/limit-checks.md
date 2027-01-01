# Limit checks

[All features](../README.md#limits-and-accounts) · **Where:** Settings → AI Tool Limits · **Systems:** Windows, macOS, Linux

## Summary

The app asks each AI tool or provider how much of your plan is left, and repeats that on a timer. The timer is five minutes unless you change it. A saved key or cookie is encrypted on this computer and is only sent to the service it belongs to.

## Details

### When a check happens

Each provider and each saved account is checked on its own schedule. A check runs when the app starts, when the chosen time has passed, and shortly after a limit window resets. The **Refresh** button on the Limits page checks every provider at once. It does not overrule a provider that asked for fewer requests.

| Setting | Choices | Default |
| --- | --- | --- |
| Refresh | Adaptive, 1, 2, 5, 15, 30 minutes | 5 minutes |
| Show Source | On, Off | Off |
| Mask account emails | On, Off | Off |
| Bars show | Remaining, Used | Remaining |
| History card | On hover, On click, Off | On hover |

**Adaptive** follows how fast a limit is being used. It checks every five minutes in normal use, and as often as once a minute when a window is filling fast.

A few providers add one switch of their own, all off at first: **Reset forecast** for Codex, **Use local DB fallback** for OpenCode and **Show quota total** for WorkBuddy.

### When a check fails

| What happened | What the app does |
| --- | --- |
| The provider asks for fewer requests | Waits at least as long as the provider said |
| The service is unavailable | Retries after a few seconds, then less and less often, up to five minutes |
| The sign-in is refused | Waits longer after each refusal, up to 32 times the chosen interval |
| Not set up or signed out | Tries again at the normal interval |

A short outage keeps the last reading on screen. Other failures remove it.

### Saved credentials

Keys and cookies you paste are stored in `limit-credentials.json` in the app profile, encrypted. The account name is encrypted too. Each provider can hold up to 21 accounts. Before saving, the app tries the credential. A refused one is not saved. If the check cannot be made, **Save anyway** is offered.

| System | What protects the file |
| --- | --- |
| Windows | Windows data protection for your user account (DPAPI). It never asks. |
| macOS | A random key kept in the Keychain. macOS may ask again after an app update. |
| Linux | A random key kept in the Secret Service keyring. It must be present and unlocked. |

Without a usable keyring on macOS or Linux nothing is saved, and the app says so. Saved accounts stay as they are.

Each encrypted record is tied to the host it was saved for. If the destination no longer matches, the credential is not sent.

### The terminal agent

The [headless agent](headless-agent.md) has no saved credentials. It uses only the sign-ins that the tools already keep on that computer.

## How it works

```mermaid
flowchart LR
  A["Settings and saved accounts"] --> B["Checks thread"]
  B --> C["Lanes: one per provider or account"]
  C --> D["Timing: is it due"]
  D --> E["Provider check"]
  E --> F["Reading or failure"]
  F --> D
  F --> G["Limits page, tray, Edge Dock"]
```

1. `Checks` in `limit_checks.rs` runs a thread named `limit-checks`.
2. `Lanes` holds one lane for each thing to check. At most two run at once here, and the separate Codex check makes three.
3. `Timing::due` decides when a lane runs next. `BurnRate` shortens the interval in Adaptive mode.
4. A saved credential is opened by `Record::open`, which first compares the destination host.
5. The result sets the next wait: interval, retry with back-off, or the provider's own delay.

### Code preview

From [`src/windows/limit_checks.rs`](../../src/windows/limit_checks.rs):

```rust
/// When the next check is due.
pub(super) fn due(&self, settings: Saved, now: Instant) -> Instant {
    match self.next {
        Next::Now => now,
        Next::Interval { started, reset } => {
            let timed = started + self.interval(settings) * refusal_intervals(self.refusals);
            reset.map_or(timed, |reset| timed.min(reset))
        }
        Next::Retry { started, at, .. } if self.failures > QUICK_RETRIES => {
            at.max(started + self.interval(settings))
        }
        Next::Retry { at, .. } => at,
    }
}
```

A refused sign-in stretches the interval, and repeated failures never retry faster than the chosen time.

From [`src/windows/limit_credentials.rs`](../../src/windows/limit_credentials.rs):

```rust
/// The credential, if it was saved here for the host it goes to. Only `InvalidData` is
/// final. After any other error it may open later. This can wait for the keyring.
pub(super) fn open(&self) -> io::Result<Credential> {
    vault::unlock(false)?;
    let credential = self.unseal()?;
    let host = tool_limits::destination(&self.check, &credential);
    (host == Some(self.host.as_str()))
        .then_some(credential)
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}
```

A saved credential is only handed out when the host it would go to is the one it was saved for.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/limit_checks.rs`](../../src/windows/limit_checks.rs) | Schedule, retries and back-off | `Lanes` |
| [`src/windows/limit_checks/burn_rate.rs`](../../src/windows/limit_checks/burn_rate.rs) | Adaptive interval | `BurnRate` |
| [`src/windows/limit_readings.rs`](../../src/windows/limit_readings.rs) | Shared shape of a reading | `Status` |
| [`src/windows/limit_credentials.rs`](../../src/windows/limit_credentials.rs) | Saved accounts and their encryption | `Record` |
| [`src/keyring.rs`](../../src/keyring.rs) | Key in Keychain or Secret Service | `unlock` |
| [`src/dpapi.rs`](../../src/dpapi.rs) | Windows data protection | `protect` |
| [`src/windows/agent_limits.rs`](../../src/windows/agent_limits.rs) | Limits for the terminal agent | `AgentLimits` |

## Limits

- No check runs while the app is closed.
- The timer cannot be set below one minute.
- Saved credentials do not move between computers, and the terminal agent cannot use them.
- On Linux a locked keyring is reported as an error. The app does not open an unlock prompt.

## More

- [Limits page](limits.md)
- [Codex accounts](codex-accounts.md), [Claude limits](claude-limits.md), [Tool limits](tool-limits.md)
- [Limit history](limit-history.md)
- [Tool quotas on Windows](../WINDOWS_TOOL_QUOTAS.md)
