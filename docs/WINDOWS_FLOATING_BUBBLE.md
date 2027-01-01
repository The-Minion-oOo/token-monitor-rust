# Windows floating bubble

Open **Settings → Window → Bubble** and turn it on. Each change is saved right away. Click the bubble to open Home or drag it where you want it. To put it on the taskbar, first turn on **Keep above taskbar** under **Window → Main Window**. **Bubble display** chooses the icon, tokens, cost, or both for Today, This Month, or Total. It also offers limits, the live rate, and [a custom layout](#drawn-displays). The bubble and Edge Dock can run together.

**Open on** is **Click** by default. **Hover (preview)** also opens the window beside the bubble after 250 ms without taking focus. The preview closes when the pointer leaves both, and clicking inside keeps it open. A minimized window goes back to the taskbar afterwards, and a maximized one previews at its normal size. The bubble stays hidden in tray-only mode and while the window is Desktop Pinned, as in Javis.

The bubble remembers its position on the selected display. If that display is unavailable it moves to the primary display, then returns when the saved display is available again. Use **Reset position** to put it back at the right edge. Fullscreen hides the bubble on the affected display. An ordinary maximized window leaves it visible.

![Windows floating bubble showing 400 Today tokens from generated usage data.](assets/windows-floating-bubble.jpg)

[Current Windows settings](assets/windows-settings-bubble.jpg)

## Drawn displays

The other choices replace the text with a small drawing, 24 DIPs high. The bubble widens to fit it.

| Bubble display | What it shows |
| --- | --- |
| Limits: first two tools' primary quotas | A percentage for each tool. With one tool, its first two windows |
| Live rate | Tokens per second |
| Limit bars | The two windows of the tool with the least left in its session, its week, or either one |
| Limit bars: first two tools | One bar for each tool |
| Custom… | Up to 12 items in my order |

**Custom…** offers the app or tool icon, one or two bars, percentages, reset times, tokens, cost, the live rate, my own text, spacers, and a dot. **Live preview** shows the items as the bubble draws them. Click **+** to add one, drag it or press the left and right arrow keys to move it, and click it to pick the tool, quota window, range, format, or font. The options open below the preview, where Javis uses a popover. The percentages follow Used or Remaining in AI Tool Limits unless an item picks its own. Text without a reading shows as faint dashes. The tray icon uses [the same editor](WINDOWS_TRAY_READOUTS.md#custom-icon) with its own items.

Limits come from readings the app already has, so choosing one never starts a provider request. The bubble shows the app icon until there is a reading. A countdown updates when its minute or hour changes.

Text I type shows up right away and is saved when I pause or leave the page. A cost with unpriced usage starts with **≥**. If the settings come from a newer version with items this one doesn't know, the first save, including a drag, copies the original file to `floating-bubble.newer-1.json` in the same folder.

Tools show their logo in its own colors with a soft edge behind it, or their first letter if they have none. Javis can also follow the most recent tool, and offers plugin items, accounts, and a rate for this device only. I left those out. Tests draw every display off screen from 100% to 300% scaling. I haven't compared these displays with Javis on a real desktop yet.

## Compare with Javis

Javis v0.108.0 can collapse its dashboard into a draggable capsule after it loses focus. It opens on click by default and has an optional hover preview and more readout choices. The Rust bubble uses its own small window, so it stays available when Home is hidden. Click opens Home, and the optional readout shows Today’s tokens. [Javis floating bubble source](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/floatingBubble.js)

In the focused replay both apps showed 400 Today tokens from the same logs. The Javis Tokens Today bubble settled at 45 × 39 pixels and opened a 340 × 650 dashboard when clicked. Rust measured 18 × 34 pixels in icon mode and 78 × 34 with the token count at 100% scaling.

### Icon size

The icon-only bubble is a 34 × 34 DIP circle with a centered **Σ**. I ran the icon renderer from Javis v0.109.0 with generated state and observed the same glyph and size. Windows confirmed a 34 × 34 pixel Rust icon at 100% scaling across launch and relaunch.

```mermaid
flowchart LR
    Icon["Icon only · Σ · 34 × 34"] --> Restore["Same position after restart"]
    Tokens["Today tokens · 78 × 34"] --> Restore
```

The automated replay covered the default icon and a saved position on the second active display. Both cases preserved focus and reopened at the same coordinates. The token mode updated from 400 to 660 while Home was hidden. The placement test also checks 34, 43, and 51 physical pixels at 100%, 125%, and 150% scaling. Direct pointer, mixed-DPI, and one-display checks for this build remain open. [Floating bubble replay](../benchmarks/windows_floating_bubble.py) · [Javis icon renderer](https://github.com/Javis603/token-monitor/blob/v0.109.0/src/electron/renderer/app.js#L11235)

## Earlier Windows display checks

| Check | One active display | Two extended displays |
| --- | ---: | ---: |
| Startup and relaunch placement, icon and count modes | 4/4 | 4/4 |
| Pointer drags saved | 1/1 | 1/1 |
| Clicks opened hidden Home | 1/1 | 1/1 |
| Fullscreen entry and exit preserved focus | 2/2 | 2/2 |
| Live update while Home was hidden | 400 → 660 tokens | 400 → 660 tokens |

I used the same Windows desktop with two 2560 × 1440 panels at 100% scaling. I dragged the bubble within the primary display in both setups. The scripted replay also placed it on the second display and checked that the saved choice survived when that display was unavailable. The actual dragged position was restored on restart.

With two displays, the bubble stayed hidden when I moved focus to the other display while the first remained fullscreen. Fullscreen on the other display and a normal maximized window left it visible. I restored the original extended layout and reran all four Edge Dock placement checks after sharing the native window code. [Focused replay and Windows event data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_floating_bubble_results.json)

```powershell
uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_floating_bubble.py --display-count 2 --output "$env:TEMP\floating-bubble.json"
```

Use `--display-count 1` with one active display. If Windows assigns another device name to the second display, pass it with `--secondary-display`.

## Code cleanup

I scanned the 33 Rust source files already in the build. The bubble and Edge Dock share the native popup setup, drawing functions, and display lookup. The bubble uses the existing collector and settings writer. It receives window notifications for fullscreen changes, with a timer fallback if Windows cannot register them.

## Large Windows replay

I repeated the 3,160-session replay on Windows build 26300 using the same pinned Tokscale scanner. Today totals matched at all 16 live updates in both apps. Rust also checked Yesterday, This Month, and Last 30 Days. The bubble was off for the large replay and enabled for the focused checks above.

| Measure per app | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today, median of 8 | 4.56 s | 3.34 s |
| Existing profile to Today, median of 8 | 1.73 s | 0.23 s |
| New turn to Today, median of 16 | 2.63 s | 1.93 s |
| Fresh profile to history, median of 8 | — | 10.00 s |
| Existing profile to history, median of 8 | — | 0.23 s |
| Private memory, open, median of 2 runs | 784 MiB | 124 MiB |
| Private memory, hidden, median of 2 runs | 644 MiB | 125 MiB |
| Open CPU, both 20-second samples | 0.470 / 0.235 CPU-s/min | 0.141 / 0.094 CPU-s/min |
| Hidden CPU, both 20-second samples | 1.128 / 1.130 CPU-s/min | 4.472 / 5.833 CPU-s/min |

Open memory includes the whole app process tree with the Javis dashboard or Rust Home visible. Rust used more CPU in both hidden-window samples. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_floating_bubble_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_floating_bubble_rust_results.json) · [Replay setup](../benchmarks/README.md#repeat-the-replay)

## Token periods

The floating bubble can show Today, This Month, or Total. Older token-count layouts still open with Today and keep their saved position.

With the same generated Codex and Claude Code logs, Javis v0.109.0 and Rust started at 400 tokens for Today, 660 for This Month, and 870 for Total. One new reply took those counts to 660, 920, and 1,130. Rust updated with Home hidden and restored each count on reopen. The replay used two extended displays at 100% scaling. [Focused replay](../benchmarks/windows_floating_bubble.py)

The Month readout waits for verified history before showing the updated count. The matching window captures, native pointer checks, and other content modes remain open.

## Estimated cost readout

The Windows floating bubble can show estimated cost for Today, This Month, or Total. The label uses the Windows tray's currency and precision. With the generated sessions, Javis v0.109.0 and Rust read the same underlying USD amounts.

| Range | Before the new reply | After the new reply |
| --- | ---: | ---: |
| Today | $0.003 | $0.00476 |
| This Month | $0.00476 | $0.00652 |
| Total | $0.00652 | $0.00828 |

Rust recovered after a Today-only refresh and updated with the main window hidden. Each saved cost mode reopened with the updated amount. The width test measured an extended cost label at 100%, 125%, and 150% scaling. The two-display replay checked placement at 100%. Javis displays $0.00476 as $0.0048 in the fixture. Rust keeps the more precise tray label. [Focused replay](../benchmarks/windows_floating_bubble.py)

Matched window captures and direct pointer behavior remain open.

## Tokens and cost together

I compared the combined Bubble display in Javis v0.109.0 and Rust with the same generated Codex and Claude Code logs. Both showed the same token counts and underlying USD amounts. The separator matched, and Rust used the existing Windows tray currency precision.

| Range | Tokens before and after one reply | USD before and after one reply |
| --- | ---: | ---: |
| Today | 400 → 660 | $0.003 → $0.00476 |
| This Month | 660 → 920 | $0.00476 → $0.00652 |
| Total | 920 → 1,180 | $0.00652 → $0.00828 |

Both builds displayed the final Total count as 1.2K. Javis displayed the price as $0.0083 and Rust displayed $0.00828 USD. The Rust replay checked two extended displays at 100%, refreshed the price after a Today scan, updated both figures with Home hidden, and restored the paired label on reopen. [Replay with `--combined-periods`](../benchmarks/windows_floating_bubble.py)

Matched window captures and direct pointer behavior remain open.
