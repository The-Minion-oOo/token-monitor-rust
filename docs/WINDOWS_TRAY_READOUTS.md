# Windows tray readouts

From the tray menu, choose **Tray Display** to show Today, This Month, or Total tokens, estimated cost, or both. The icon is then the logo of the tool with the most tokens of that time, or the highest cost for a cost display. Choose **App Icon Only** to hide the readouts. **Custom** opens **Settings → Window → Tray** for [my own icon](#custom-icon), per-tool rows, and Codex quota. There I can also put a small Σ in the corner of the provider logos. Costs use the currency selected in Settings. Each change is saved right away and reopens with the app. A new installation starts with only the app icon, as Javis v0.112.0 does. An installation from an earlier version keeps today's tokens and cost, or what you chose.

In **Settings → Window → Tray**, **System Tray** shows or hides the icon and **Tray text** offers the same choices as the menu. With the icon off, the taskbar icon always shows and closing the main window quits the app, even with the Edge Dock on. An open Dashboard keeps it running until that closes too. [Tray-only mode](#window-presentation)

Quota presets and custom quota items use **Sample quota readings** in the editor until a current reading arrives. The taskbar icon, tooltip, and menu keep showing current readings when available.

Click the icon to bring the main window to the front with the page it last showed. In tray-only mode a second click hides it again. Hover over the tray icon for a quick view. Right-click for the readouts, **Refresh Now**, and **Open View**. A failed collection shows usage as unavailable until it recovers. Partly priced usage identifies the cost as a subtotal.

![Current tray controls under Settings Window.](assets/windows-settings-tray.jpg)

[Original test capture](assets/windows-tray-readouts.jpg)

**Show Codex quota** is optional. It shows the same reading as Home and the other surfaces: the newer of the last Codex Limits check and the latest supported local record. After a sign-out, or with another Codex profile selected, local records don't fill in. A local record expires after 15 minutes, a check after a few minutes, and each window at its reset. The app checks a bounded set of recent rollouts and watches older rollouts for changes when using Live or Smart collection. Reading local logs needs no account sign-in. Limits of other providers come from the [background checks](WINDOWS_TOOL_QUOTAS.md#background-checks). [Codex rollout test fixture](https://github.com/openai/codex/blob/main/codex-rs/rollout/src/tests.rs) · [Parity checklist](PARITY_CHECKLIST.md#10-limits-and-subscriptions-for-the-first-two-tools)

For current account limits and reset times, open **Limits** from the page menu. [Codex limits on Windows](WINDOWS_CODEX_LIMITS.md)

## Open View and readout rows

The tray groups Home, Dashboard, Projects, Sessions, Limits, Devices, Trends, and Status under **Open View**. From December 15 to January 31 the [yearly recap](WINDOWS_RECAP.md) is there too. Javis has no Devices entry, and puts Dashboard and the recap in the main menu. Refresh, Settings, and Quit stay in the main menu.

**Refresh Now** says **Refreshing…** and can't be chosen again while its refresh runs. If that refresh fails, a Windows notification gives the reason. Automatic refreshes and the refresh button in a window never send one.

The menu, readouts, and tooltip use the app's language and change with it right away, without a restart. Entries that Javis also has use the same wording.

```mermaid
flowchart LR
    Tray["Rust tray menu"] --> Refresh["Refresh Now"]
    Tray --> Views["Open View"]
    Tray --> Usage["Usage and quota readouts"]
    Tray --> Settings["Settings"]
    Tray --> Quit["Quit Token Monitor"]
    Views --> Main["Home · Dashboard · Projects"]
    Views --> Details["Sessions · Limits · Devices · Trends · Status"]
```

I used the same generated Codex and Claude Code sessions and custom prices in both apps. Today went from 400 tokens and $0.00300 to 660 tokens and $0.00476 after a new reply. The Rust menu also accepted four tool rows and a quota row together. The Win32 test verifies the eight submenu command IDs and their destinations as the menu is rebuilt with zero, five, and zero readouts. The Javis comparison uses its Windows menu template and the running tray composer. Taskbar placement, hover, and keyboard delivery still need a desktop check. [Windows tray replay](../benchmarks/windows_tray_readouts.py) · [Javis menu source](https://github.com/Javis603/token-monitor/blob/v0.109.0/src/electron/tray.js)

## Tray Display presets

```mermaid
flowchart LR
    Tray["Tray Display"] --> Presets["Today · This Month · Total"]
    Presets --> Usage["Tokens · Cost · Tokens + Cost"]
    Tray --> Drawn["Limits · Live rate · Limit bars"]
    Tray --> Icon["App Icon Only"]
    Tray --> Custom["Custom → Windows Settings"]
```

I checked the labels and selected state for the first eleven shared choices against Javis v0.109.0's Windows menu template. In Rust, each preset updates the saved rows and tooltip. **Custom** opens the existing tray controls. The tests verify native checkmarks after rebuilding the menu, restart with a saved preset, and replace a custom layout from the menu. The Windows taskbar and pointer checks remain open. [Javis Windows menu source](https://github.com/Javis603/token-monitor/blob/v0.109.0/src/electron/tray.js)

## Drawn icon

Six more choices draw the icon itself with the readings. **Show Token Monitor badge on provider icons** adds a small mark of the app to a provider’s logo and starts off.

| Tray Display | Icon |
| --- | --- |
| AI Tool Limits | The first two tools' percentages, one above the other |
| Live rate (tok/s) | Tokens per second |
| Session, Weekly, and Lowest Remaining Limit Bar | The two windows of the tool with the least left |
| All Tools Limit Bars | One bar for each of the first two tools |

The tooltip and menu say the same in words. Percentages follow Used or Remaining in AI Tool Limits. The text and bars are black or white to match the taskbar. The icon changes only when its content, colours, or size changes, and Windows gets the old one back each time. Without a reading the app icon returns.

Limits come from readings the app already has, so a drawn icon never starts a provider request. Javis also puts the tool's logo beside the bars. A Windows tray icon is square, so I use the whole square for the readings. Tests draw each icon off screen from 16 to 48 pixels and count the Windows handles after 300 changes. I haven't checked it on a real taskbar yet. At 100% scaling the live rate's unit is hard to read.

## Custom icon

**Custom…** in **Tray text** and **Bubble display** opens the same editor. The tray and the bubble each keep their own items, and picking another display keeps them for later. [Items and options](WINDOWS_FLOATING_BUBBLE.md#drawn-displays)

Logos keep their own colours. One in a single colour is black or white to match the taskbar, and a logo on its own fills the icon.

The tray wraps the items over up to three lines and scales them to the icon, so one to three work best. **Tooltip and menu** below the editor holds the text rows. Custom rows saved before this change load as they were and keep the app icon until I add items. If the file has items from a newer version, the first save copies it to `tray-layout.newer-1.json` in the same folder.

## Edge Dock from the tray

Open the tray menu and choose **Edge Dock** to show or hide the dock, switch between Auto-hide, Always visible, and Fullscreen auto-hide, or move it from one edge to the other. The display and fullscreen choice stay in **Settings → Window → Edge Dock**.

```mermaid
flowchart LR
    Tray["Tray → Edge Dock"] --> Show["Show Edge Dock"]
    Tray --> Mode["Auto-hide · Always visible · Fullscreen auto-hide"]
    Tray --> Side["Left · Right"]
```

I compared the shared labels, checkmarks, and callbacks with the Javis Windows menu. The Rust tests check native command IDs after rebuilding the tray menu and reopening with saved controls. Changing the edge from the tray keeps the saved display and fullscreen choice. A failed save opens Edge Dock settings with the existing warning. Native taskbar delivery stays open. [Edge Dock settings](WINDOWS_EDGE_DOCK.md) · [Javis menu source](https://github.com/Javis603/token-monitor/blob/v0.109.0/src/electron/tray.js)

## Window Presentation

The Windows tray can switch between **Tray Popover**, **Floating Above Apps**, **Normal Window**, and **Desktop Pinned**. Settings, the caption pin, and the tray share the saved selection. Choosing the current mode brings the window forward.

**Tray Popover** is the same choice as **Tray-only mode** in Settings. The main window hides and leaves the taskbar. Clicking the tray icon opens it beside the icon, and it closes when it loses focus. Unfinished subscription and top-up entries stay, but a typed API key is cleared. The window can't be maximized in this mode. Leaving the mode puts the window back where it was, maximized if it was before. **Desktop Pinned** keeps the window behind other apps at a fixed place and size.

The menu choices and order match Javis. The Windows tests rebuild the native menu, check the saved selection after reopening, and check popover placement on each side of the taskbar. Clicking the tray icon, focus changes, and direct keyboard delivery on a real taskbar remain open.

Use **Hide taskbar icon** in Window → Tray to keep Home on the desktop without its taskbar entry. The setting waits for the notification tray before applying. It isn't shown with the tray icon off or in tray-only mode. [Matched Windows settings](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#windows-taskbar-visibility)

## Earlier comparison with Javis

I ran both Windows apps with the same generated Codex and Claude Code sessions and custom model prices. Javis v0.108.0 offers token and cost presets and a custom composer that can draw Windows tray bitmaps. That build used the Rust icon, Windows tooltip, and native menu. I checked Javis’s custom composer against the running app’s usage reports. [Javis tray settings](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/configuration.md) · [Javis Windows tray code](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/main.js#L5124-L5151)

| Today | Tokens in both apps | Estimated USD in both apps |
| --- | ---: | ---: |
| Initial fixture | 400 | $0.00300 |
| After a new Claude Code turn | 660 | $0.00476 |

The Rust replay checks per-tool rows, This Month and All Time, startup with saved settings, and hidden-window updates. It also expires one quota window while leaving the other visible, receives a quota update from a resumed older rollout, and withholds old usage after a failed scan. I saved a separate layout through Windows Settings for the screenshot. The Rust replay reads the rows reported by the app after it updates its tray menu. [Focused replay data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_tray_readouts_results.json)

```powershell
foreach ($engine in 'electron', 'rust') {
    uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_tray_readouts.py $engine `
        --output "$env:TEMP\windows-tray-readouts-$engine.json"
    if ($LASTEXITCODE -ne 0) { throw "$engine tray replay failed" }
}
```

## Code cleanup

I scanned the 25 Rust source files already in the build. The tray shares the app’s usage reports, cost formatter, and profile writer. Tray and export now use the same range selection. The tray keeps its native menu commands and updates the text in place as the reports change.

## Large Windows replay

I repeated the 3,160-session replay on Windows build 26300 with the same pinned Tokscale scanner. Each app ran eight fresh launches, eight launches with saved profiles, and two runs of eight live updates. Today totals matched at every update. The Rust run also checked Yesterday, This Month, and Last 30 Days. Optional quota reads were off in the large replay and on in the focused replay above.

| Median | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today | 4.63 s | 3.33 s |
| Existing profile to Today | 1.72 s | 0.23 s |
| New turn to Today | 2.64 s | 1.93 s |
| Private memory, open | 776 MiB | 125 MiB |
| Private memory, hidden | 605 MiB | 125 MiB |

Open memory covers the whole app process tree with the Javis dashboard or Rust Home visible. The two hidden samples used 0.894 and 1.175 CPU-seconds per minute on Javis and 4.573 and 5.159 on Rust. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_tray_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_tray_rust_results.json) · [Replay setup](../benchmarks/README.md#repeat-the-replay)
