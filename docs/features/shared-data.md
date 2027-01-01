# Shared data

[All features](../README.md#phone-and-other-computers) · **Where:** Settings → Multi-device Sync → This device, Additional sync, Host hub on this device · **Systems:** Windows, macOS, Linux

## Summary

Nothing leaves this computer for a Hub until you connect to one or host one. Then token totals, costs, model names and your limits go out, and the more personal things (session details, project names, titles, spend) stay off until you switch them on. Prompts, replies and folder paths are never sent.

Anyone with the Hub secret can read what the Hub holds.

## Details

### Always sent with usage

| Data | What is in it |
| --- | --- |
| Device | A device ID, the computer name (or your chosen Device ID), system, system version, processor type, kind of computer (such as desktop or laptop), app version |
| Totals | Tokens and estimated cost for Today, This Month and All Time, split by tool and by model |
| Daily history | Daily totals per tool and model |
| Tools | Which tools are tracked |
| Limits | Provider, plan name, used and remaining amounts, reset times, status, and a hashed account key |

Model names are sent as part of the totals. A name that looks like a path or is too long is replaced by **Other models**.

Limits go out without a sign-in credential, an email address or a name you typed. Addresses are removed from plan names.

### Switches for a saved Hub

| Setting | Adds | Default |
| --- | --- | --- |
| Share local usage with this Hub | The table above. Nothing is uploaded when off. | On in the new Hub form |
| Spend from balances | Balances, spend today, this week, this month and all time | Off |
| Lifetime usage history | Older usage, daily models and activity totals | Off |
| Session usage | Token counts per session, with a scrambled ID and no name | Off |
| Session details | Cost, models, start and last use, and which session started it | Off, needs Session usage |
| Project names | Project folder name with its tokens and clients; with Session details also cost and models | Off, needs Session usage |
| Session titles | Titles of Codex sessions, cut to 160 characters | Off, asks to confirm |

Titles can reveal client or work names. The app asks "Share session titles?" before the first send, and the Hub must also allow them.

### Switches when this computer hosts

The host page has **Spend from balances**, **Lifetime usage history**, **Session usage**, **Session details** and **Project names**, all off. **Allow devices to sync session titles** controls what the Hub accepts from other devices and is off.

### Other sharing, each asked for on its own

| Setting | What it shares | Default |
| --- | --- | --- |
| Share your subscriptions with this Hub? | Plans, prices, dates, notes and account names, which every device with the secret can read and change | Asked once per Hub |
| Share totals with Hub (system monitor) | Processor, memory, graphics, network, disk and storage readings. Process names stay local. | Off |
| Shared settings: Model aliases, Custom pricing, Account labels | What you read or save by hand. Labels you type are stored on the Hub. | Not sent until you save |

Automatic sync of aliases and pricing starts only after you choose **Start with Windows values** or **Start with Hub values**. While it runs, account order is uploaded too. **Stop automatic sync** ends it.

Balances you write under top-ups stay on this computer.

### What the phone reads

The phone reads the Hub's combined snapshot, so it sees whatever every device sent. Other devices, including the original Token Monitor app, can upload account names and email addresses with their limits, and the Hub passes those on.

### Turning things off

Turning a switch off asks the Hub to remove what was shared. If the Hub can't be reached, the removal stays pending and the app says so, with **Retry now** and **Stop trying**. Buttons such as **Remove shared titles** and **Remove project names** do it on demand.

## How it works

```mermaid
flowchart LR
  A["Local scan"] --> B["Switches for this Hub"]
  C["Limit readings"] --> B
  B --> D["Known::offer builds the device record"]
  D --> E["Sender uploads at most 2 MiB"]
  E --> F["Hub strips what it does not allow"]
  F --> G["Phone and other computers"]
```

1. `Known::offer` in `src/windows/outgoing.rs` is the one place that builds what goes to any Hub.
2. `sender_device` in `src/hub_wire.rs` writes the device, totals and history.
3. `Shared::upload` in `src/windows/shared_limits.rs` adds limits, and removes money unless Spend is on.
4. `src/hub_client/sender.rs` sends it. A body that is too large is retried with fewer days.
5. `src/hub/uploads.rs` removes titles the Hub has not allowed.

### Code preview

From [`src/windows/shared_limits.rs`](../../src/windows/shared_limits.rs):

```rust
    pub(super) fn upload(&self, spend: bool) -> Option<Value> {
        self.own.as_ref()?;
        let mut limits = self.written.clone();
        let rows = limits["providers"].as_array_mut().into_iter().flatten();
        for row in rows.filter_map(Value::as_object_mut) {
            if !spend {
                row.shift_remove("balance");
            }
            if let Some(windows) = row.get_mut("windows").and_then(Value::as_array_mut) {
                if !spend {
                    windows.retain(|window| window["metric"] != "spend");
                }
                for window in windows.iter_mut().filter_map(Value::as_object_mut) {
                    if let Some(detail) = window.shift_remove("spendDetail")
                        && spend
                    {
                        window.insert("detail".into(), detail);
                    }
                }
            }
        }
        limits["updatedAt"] = stamp(Utc::now()).into();
        Some(limits)
    }
```

This removes every balance and spend window when spend sharing is off.

From [`src/windows/outgoing.rs`](../../src/windows/outgoing.rs):

```rust
        let mut usage = self.usage;
        if !to.lifetime_history {
            usage.archive = None;
        }
        let mut summary = crate::hub_wire::sender_device(to.device, usage, self.stamp, interval);
        let tracks = |tool| !self.untracked.contains(&tool);
        crate::hub_wire::name_tracked(&mut summary, tracks);
        if let Some(limits) = to.limits {
            summary["limits"] = limits;
        }
        let projects = to.sharing == SessionSharing::Projects;
        if projects {
            let days = self.days.and_then(|days| days.as_ref().ok());
            let known = days.and_then(|days| days.projects.as_ref());
            crate::hub_wire::add_projects(&mut summary, known, to.details);
```

This drops the lifetime archive unless it is allowed, and adds projects only when project sharing is on.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/outgoing.rs`](../../src/windows/outgoing.rs) | Builds the upload from the switches | `offer` |
| [`src/hub_wire.rs`](../../src/hub_wire.rs) | The device record that is sent | `sender_device` |
| [`src/windows/shared_limits.rs`](../../src/windows/shared_limits.rs) | Limits that may be shared | `Shared` |
| [`src/hub_client/sender.rs`](../../src/hub_client/sender.rs) | The upload itself | `run` |
| [`src/hub/uploads.rs`](../../src/hub/uploads.rs) | What the Hub keeps | `full` |

## Limits

- A Hub does not encrypt `http://` traffic. Use a private network, Tailscale or HTTPS.
- Removing something needs the Hub to be reachable.
- The [headless agent](headless-agent.md) has its own options for what it sends.
- [iCloud sync](icloud-sync.md) shares different data and does not use a Hub.

## More

- [Connect to a Hub](connect-to-a-hub.md)
- [Host a Hub](host-a-hub.md)
- [Pair a phone](pair-a-phone.md)
- [Subscriptions](subscriptions.md)
- [Data shared with Android](../ANDROID_HUB.md#data-shared)
- [Shared settings notes](../WINDOWS_HUB_SHARED_SETTINGS.md)
- [Upload notes](../WINDOWS_HUB_UPLOADS.md)
