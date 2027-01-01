# Devices

[All features](../README.md#main-window) · **Where:** the Devices view of the main window · **Systems:** Windows, macOS, Linux

## Summary

Devices lists every computer on the Hub that this one hosts or connects to, with what each used in the selected range. Without a Hub it shows only this computer. The same Hub data also feeds the all-device totals in other views.

## Details

### The view

Rows are sorted by tokens, then this computer before others and online before offline. Each shows the name (with **you** on this computer), tokens, cost, a usage bar and when it last synced. Open a row for the tools and models behind the bar. Offline devices are shown dimmed. Tools that a device didn't report appear as unclassified.

### How other devices count

- This computer always counts with its own reading, so its numbers don't wait for the Hub and aren't counted twice.
- Another device counts with what it reported last, until the day or month of that report ends. Its All Time stays.
- While the Hub is away, the last numbers still count and a line under the total says how old they are.
- If some devices didn't report a range, the total says **Usage from available devices**. Ranges other than Today, This Month and All Time may need **Download Hub history for all-device views and exports**.
- Where a total means only this computer, its heading says **This device**.
- A device is one ID. If two apps on one computer send under two IDs, that usage counts twice.

### Managing devices

The list under **Settings → Multi-device Sync** shows each device's name, system and sync time, with an icon you can choose (Desktop, Laptop, Mini PC, Workstation, Linux/WSL, Server, Cloud VM). The detected kind is used until you choose one.

| Action | What happens |
| --- | --- |
| Remove, on an offline device | Press again within three seconds to confirm |
| Device ID | Names this computer on every Hub. Each Hub removes the old ID after a change |
| Stop trying | Ends the retries to remove an old ID from a Hub that can't be reached |

A device is offline when its last upload is older than ten minutes, or twice its own upload interval, whichever is longer. A removed device can come back with a new upload from someone who has the Hub's secret.

### Limits from other devices

The Limits page also shows the accounts of other devices for the providers that are turned on here. See [Limits](limits.md).

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Device ID | Your own text, or automatic | Automatic |
| Download Hub history for all-device views and exports | On, off | Off |
| Include other devices in the live rate | On, off | On |

### What is sent

Nothing leaves the computer unless you host a Hub or connect to one and turn on sharing. See [Shared data](shared-data.md).

## How it works

```mermaid
flowchart LR
  A["Other devices"] --> B["Hub"]
  B --> C["DeviceFeed"]
  C --> D["AllDevices<br/>all_devices.rs"]
  E["This computer's own reading"] --> F["Devices view rows"]
  D --> F
  D --> G["Totals in other views"]
```

1. The Hub or the Hub client gives a feed of `DeviceSummary` rows.
2. `TrayApp::read_devices` builds this computer's row from its own usage and one row per other device.
3. Rows are rebuilt only when usage, the feed, the period or the day changes.
4. `all_devices.rs` adds the other devices to the totals in the other views.

### Code preview

From [`src/hub/devices.rs`](../../src/hub/devices.rs):

```rust
    pub(super) fn stale(&self, now: DateTime<Utc>) -> bool {
        (now - self.received).num_milliseconds() > DEFAULT_STALE_MS.max(self.interval_ms * 2)
    }
```

This decides when a device counts as offline.

From [`src/windows/devices.rs`](../../src/windows/devices.rs):

```rust
        rows.sort_by_key(|device| {
            let tokens = std::cmp::Reverse(device.tokens());
            (tokens, !device.local(), device.stale)
        });
```

Usage decides the order, with this computer and online devices first on a tie.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/devices.rs`](../../src/windows/devices.rs) | Devices view and Home section | `View` |
| [`src/windows/all_devices.rs`](../../src/windows/all_devices.rs) | Sums across devices | `AllDevices` |
| [`src/windows/dashboard_window/devices.rs`](../../src/windows/dashboard_window/devices.rs) | Device picker in the separate Dashboard | `picker` |
| [`src/windows/shared_limits.rs`](../../src/windows/shared_limits.rs) | Limits sent and received | `Shared` |
| [`src/windows/device_icons.rs`](../../src/windows/device_icons.rs) | Device icons and the icon menu | `menu` |

## Limits

- Sessions, Projects and Home show other devices' work only as far as they share it.
- The [headless agent](headless-agent.md) sends limits only if you choose them in its setup.
- The same account on two computers can show twice when a provider doesn't say whose it is.

## More

[Host a Hub](host-a-hub.md) · [Connect to a Hub](connect-to-a-hub.md) · [Shared data](shared-data.md) · [Home](home.md) · [Limits](limits.md) · Test results: [Hub devices](../WINDOWS_HUB_DEVICES.md)
