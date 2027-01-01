# System monitor

[All features](../README.md#dashboard) · **Where:** Dashboard window → System; main window → Home; Edge Dock · **Systems:** Windows, macOS, Linux

## Summary

The system monitor shows how busy the computer is while your tools work: processor, memory, graphics, network, disk and storage. It starts off. Turn it on under **Settings → General → Experimental features**.

![The System page with this computer and two made-up devices from a Hub.](../assets/system-monitor-fleet.jpg)

## Details

### Where it shows

| Place | What you get |
| --- | --- |
| Dashboard, **System** tab | A line per part over 1, 5 or 15 minutes, the busiest programs with a search and **Group by app**, and other devices |
| Home, **System** section | The last minute; turn it on under **Settings → Main** |
| Edge Dock item | A ring per part and a card with the last minute |

Select a program to see its figures over time. **Pause** freezes the page. Temperatures and power appear only where the computer reports them without extra rights. **Storage** is how full the drive with your home folder is; other drives don't count.

On Windows a program's disk figures count everything it reads and writes, including from the file cache.

### Sharing with other computers

| Setting | Choices | Default |
| --- | --- | --- |
| Experimental features → System monitor | On, Off | Off |
| Multi-device Sync → Share totals with Hub | On, Off | Off |

Sharing is allowed for one Hub and one device name, so another Hub asks again. The Hub needs a secret.

Only totals go to the [Hub](shared-data.md): processor and graphics shares, memory used and its size, network and disk speeds, and the home drive's size and free space. Program names never leave the computer. The Hub keeps the last reading in memory for 45 seconds and writes no file. A [headless agent](headless-agent.md) shares the same with `--system`.

### What is saved and when it runs

`system-monitor.json` keeps whether the monitor is on and which Hub may have your totals. Readings stay in memory. Nothing is read while no part of the monitor can be seen and nothing is shared. While one is visible, the app reads about once a second, and programs about every three seconds.

## How it works

```mermaid
flowchart LR
  OS["Operating system"] --> S["Sampler"]
  S --> M["Monitor<br/>background task"]
  M --> V["Dashboard, Home<br/>and Edge Dock"]
  M -->|"totals only"| H["Hub"]
  H -->|"other devices"| M
```

1. A surface tells the monitor what it needs while it is visible.
2. `run` in `service.rs` creates a `Sampler` and reads through the platform source.
3. Readings are kept for up to 15 minutes in memory.
4. With sharing on, `Reading::shared` builds the row, sent about every 10 seconds while someone watches and every 30 otherwise.
5. The Hub's other devices are asked for only while a surface shows them.

### Code preview

From [`src/system_monitor.rs`](../../src/system_monitor.rs):

```rust
    /// What a Hub may know. It has no names of programs and none of the graphics cards.
    pub(crate) fn shared(&self, device: &str) -> Option<Value> {
        let mut row = json!({
            "deviceId": device,
            "cpu": self.cpu,
            "ram": self.ram,
            "gpu": self.gpu,
            "rx": self.received,
            "tx": self.sent,
            "read": self.read,
            "write": self.written,
            "total": self.total,
        });
        // …
```

This list is everything a Hub receives, apart from storage, which is added when known.

From [`src/windows/system_monitor/settings.rs`](../../src/windows/system_monitor/settings.rs):

```rust
    pub(in crate::windows) fn shares(&self, target: Option<&str>) -> bool {
        let allowed = self.0.value.share_target.as_deref();
        self.enabled() && allowed.is_some() && allowed == target
    }
```

Sharing happens only for the exact Hub and device name that were approved.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/system_monitor.rs`](../../src/system_monitor.rs) | Readings, programs, what is shared | `Sampler` |
| [`src/system_monitor/service.rs`](../../src/system_monitor/service.rs) | Timing, history and Hub requests | `Monitor` |
| [`src/system_monitor/windows.rs`](../../src/system_monitor/windows.rs) | Windows source | `Source` |
| [`src/system_monitor/linux.rs`](../../src/system_monitor/linux.rs) | Linux source | `Source` |
| [`src/system_monitor/mac.rs`](../../src/system_monitor/mac.rs) | macOS source | `Source` |
| [`src/windows/system_monitor.rs`](../../src/windows/system_monitor.rs) | Page state, ranges and pause | `pause_button` |
| [`src/windows/system_monitor/panel.rs`](../../src/windows/system_monitor/panel.rs) | Program table and device details | `table` |
| [`src/windows/system_monitor/settings.rs`](../../src/windows/system_monitor/settings.rs) | The two switches | `Settings` |
| [`src/hub/system.rs`](../../src/hub/system.rs) | The Hub's short-lived readings | `FRESH` |

## Limits

- What a system doesn't report is shown as missing.
- An older Hub can't pass the readings on. Javis's Hub does from v0.117.0, with storage from v0.118.0.
- The clock under a line always uses 24 hours.

## More

Related: [Dashboard](dashboard.md), [Home](home.md), [Edge Dock](edge-dock.md), [Host a Hub](host-a-hub.md), [Headless agent](headless-agent.md)

Older notes: [SYSTEM_MONITOR.md](../SYSTEM_MONITOR.md)
