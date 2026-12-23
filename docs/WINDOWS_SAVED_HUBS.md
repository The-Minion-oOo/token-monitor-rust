# Saved Hubs on Windows

Open **Settings → Multi-device Sync**. Enter the address, secret and an optional name, then choose **Save and connect**. A saved connection resumes when the app starts. **Connect once** opens a temporary connection and **Disconnect** turns off automatic reconnect.

Choose a row under **Saved Hubs**, then choose **Connect saved Hub**, **Edit saved Hub**, or **Remove saved Hub**. The name above the usage total belongs to the active connection. Editing a Hub at the same address can keep its existing secret. Enter a fresh secret when changing the address. Windows protects each saved credential for the current user, with the saved profile ID and address bound to it. [Windows Data Protection API](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata)

The receiver clears the old usage when a switch succeeds. Removing the active saved Hub leaves the receiver disconnected and selects a remaining entry for the next manual connection. Javis v0.108.0 switches to its first remaining profile on removal. A saved secret rejected by the Hub pauses automatic reconnect until the next manual connection. Other replies, such as a proxy page while the Hub restarts, are retried. Redirects are never followed. [Javis profile behavior](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/hubProfiles.js)

## Share local usage

Connect to a saved Hub and select **Share local usage with this Hub**. The option starts off for each saved Hub. It sends the available Today, This Month and All Time totals collected on this computer. Changing the saved address or secret turns sharing off for that profile.

Disable the option to stop uploads. Use **Remove device** on the receiving Hub to clear usage already shared. [Windows sender replay](../benchmarks/windows_hub_usage_sender.py)

With local usage sharing on, choose **Share session usage** to send session token counts. Hubs with daily support receive the current day and the previous 30 days. Older compatible Hubs receive Yesterday, This Week, Last 7 Days and Last 30 Days. The Hub receives opaque session identifiers. [Session sender replay](../benchmarks/windows_hub_session_sender.py)

**Share Codex session titles** is off by default. Turn it on for a saved Hub that allows title sharing to send names from the local Codex session index. Prompts, previews and transcripts stay on this computer. Titles are available for the native Codex index when collection uses a single Codex source.

Turn off title sharing to remove these titles from that Hub. Turning off its session or usage sharing, changing its address or secret, or removing the saved Hub also requests removal. Windows keeps a pending cleanup for the original connection if the Hub is unavailable. [Title sender replay](../benchmarks/windows_hub_title_sender.py)

## Windows replay

I used separate loopback Rust and Javis v0.108.0 Hubs with different credentials. The saved Rust Hub reported 350 and 560 Today tokens. The Javis Hub reported 100, 210 and 390. The local Windows Hub stayed at 770 tokens while the remote profile changed.

I switched to Javis while the receiver was retrying the Rust Hub, restarted into the saved Javis connection and checked that an explicit disconnect survived restart. Both cross-used secrets were rejected. A rejected saved secret stayed paused after a new launch. After removing the saved profiles, the list stayed empty on restart. The Windows tests also check that a failed save keeps the existing selection and that a profile rejects a protected credential copied from another profile. [Replay script](../benchmarks/windows_saved_hubs.py) · [Raw results](../benchmarks/windows_saved_hubs_results.json)

## Windows usage regression

I reran the 3,160-log Codex and Claude Code workload on Windows build 26300 with no saved Hubs in the benchmark profiles. Both raw files record the Rust executable built from `4abdaf931f508213dfc14d7f9022612506190851` and the pinned scanner.

| Measurement | Result | Samples |
| --- | ---: | --- |
| Cold usage ready | 3,576.5 ms median | 2 starts, 3,397 and 3,756 ms |
| Warm usage ready | 255 ms median | 2 starts, 247 and 263 ms |
| Live usage update | 1,950.5 ms median | 4 edits |
| Dashboard private memory | 139.9 MiB | 5-second interval |
| Hidden private memory | 140.8 MiB | 5-second interval |
| Hidden CPU | 18.9 CPU seconds per minute | 5-second interval, extrapolated |

[Raw Windows benchmark](../benchmarks/windows_saved_hubs_legacy_rust_results.json) · [Benchmark runner](../benchmarks/windows_baseline.py)
