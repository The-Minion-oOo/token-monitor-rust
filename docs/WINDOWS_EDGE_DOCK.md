# Windows Edge Dock

Open **Settings → Window → Edge Dock**, enable the dock, and pick a screen edge and display. Each change is saved right away. The dock goes to the left, right, top or bottom edge. Drag the open rail to move it along its edge, to another edge or to another display. Click Sessions for Session history, or any other item for Home.

| Visibility | What the dock does |
| --- | --- |
| Auto-hide | The handle grows as the pointer approaches. Hover over it to reveal the rail and a card. |
| Always visible | The rail stays open and the cards close after you leave. |
| Fullscreen auto-hide | The rail stays open, then folds to its handle while an app is fullscreen on that display. |

The dock uses the same usage and pricing reports as Home. Limits items show readings the app already has from Home, the limits pages, or local Codex and Claude Code files, and drop them once they expire. The dock works with the main window hidden and keeps your saved display choice if it needs to use the primary display temporarily.

Visible rail numbers follow **Token number animation** in Appearance. **Reduce motion** updates them at once. Session details show how many sessions are running or waiting.

**Show on all displays** is off by default. It puts a dock with the same items on every display. I can drag each one within its display, and it goes back to that place when the display is connected again, also as the main display or with another scaling. **Screen edge** moves the docks I never dragged. Turning the setting off brings the single dock back to its own place. [Javis displays](https://github.com/Javis603/token-monitor/blob/v0.113.0/docs/architecture.md)

**Hide during fullscreen** is on by default. Turn it off in Edge Dock settings to keep the dock visible during fullscreen on its display. Fullscreen auto-hide replaces this setting. The same settings page shows the latest Codex quota with screen-reader labels. [Windows desktop acceptance](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_DESKTOP_ACCEPTANCE.md)

![Windows Edge Dock with the Today usage card open.](assets/windows-edge-dock.jpg)

[Current Windows settings](assets/windows-settings-edge-dock.jpg)

![Today cards before and after the row fix, with 3, 7 and 11 tools.](assets/windows-edge-dock-card-rows.png)

## Compare with Javis

I compared against Javis v0.108.0 on the same Windows desktop and synthetic logs. Both rails showed 400 Today tokens. The Javis rail showed `$0.00` at its usual precision. The Rust card showed the full small estimate of `$0.003 USD`, with 140 Codex tokens and 260 Claude Code tokens. I checked Javis's left and right rails and used its hover and hide timings as the reference for Rust. [Javis Edge Dock settings](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/configuration.md) · [Javis placement and timing](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/edgeDock/geometry.js)

Drag the rail to any edge and it docks there. Along the top and bottom its items stand side by side, and the cards open below or above it. Near a corner the rail goes on to the next edge once half of it is past the corner. Beside a taskbar on the same edge it keeps a small gap. Dropped farther inside, it floats where I left it, with round corners on both sides, and stays on that spot after a restart. A floating rail is always shown. Javis moves between the shapes with a short animation, bends the rail around a corner and shows where it would land. Rust changes the shape at once.

The placement tests cover a display that goes and comes back, a changed main display, mixed scaling and mirrored displays without a second monitor. I also compared the docks on two real displays with Javis. [Edge Dock on two displays](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#edge-dock-on-two-displays) Dragging with a pointer on real displays still needs a check.

The Rust dock covers the configurable rail, placement on all four edges, floating placement, the three visibility modes, and sizes. It doesn't offer plugin items.

On Windows 11 the dock has blurred glass behind it, tinted by the **Glass** value of Appearance. **Glass style** in the settings of the dock follows the widget, or turns the blur on or off for the dock. Without the blur, and on Windows 10, the background covers at least 90%. While Windows shows no transparency or uses high contrast, it is solid.

A card is up to 520 points high, and the mouse wheel scrolls to the rest, as in Javis. A usage card switches between tools and models. A click on a session with subagents opens the list of them below it. The circle of a waiting session pulses in the same rhythm, and **Updated** counts the minutes. An open card writes its minutes again every 30 seconds. A closed one has no timer.

### Language

The rail and its cards use the app's language and change with it right away. Entries that Javis also has use the same wording. A test measures the texts in all seven languages against the space they have at 100% scaling and the default text size. A long session or tool name still ends with an ellipsis.

### Rail placement

The Windows rail is 64 DIPs wide, curves into the screen edge at both ends, and starts 30% of the usable vertical travel down its display. Opening a card keeps the dock on the same edge. The shared hit-test and paint boundaries keep the rows aligned at fractional scaling.

```mermaid
flowchart LR
    Display["Work area of the display"] --> Position["30% of usable vertical travel, or where I dropped it"]
    Position --> Rail["64 DIP rail at the chosen edge"]
    Rail --> Card["Card for the item"]
```

I replayed the four left and right placement cases on two extended displays at 100%. All four Rust cases preserved focus and updated from 400 to 660 Today tokens while Home was hidden. I also checked Javis v0.109.0’s 64 DIP always-visible rail on both edges. The configured single Javis item used 120 DIPs of vertical space. The three Rust rows used 174 DIPs then and use 250 DIPs with the curved ends and the quota ring. The one-display, mixed-DPI, and direct pointer checks for this build remain open. [Focused replay](../benchmarks/windows_edge_dock.py) · [Javis placement source](https://github.com/Javis603/token-monitor/blob/v0.109.0/src/electron/edgeDock/geometry.js)

The usage cards list every tool or model, the largest first, under the total and the cost. A long list scrolls. The rail stays in place while the card grows. Javis shows six tools before its list scrolls. [Javis card list](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/renderer/edgeDock/dock.js#L2286)

### Size, trigger area and colours

**Size** scales the rail to 85%, 100%, or 125%. **Custom** goes from 75% to 150% in steps of 5. **Detail window size** scales the cards and follows the rail until I choose another size. A large rail stops growing when it fills the usable screen height. The dock follows a slider while I drag it and the size is saved when I let go.

**Reveal trigger area** sets where the pointer opens a hidden dock. **Dock span** uses the screen edge beside the whole rail, and **Near the handle only** uses the handle. **Highlight low limits in colour** is off by default. It marks a limit at 25% remaining and again at 10%.

The names, defaults, ranges, and percentages match Javis v0.108.0. Tests cover older saved settings, reopening each choice, and separate rail and card scaling. I haven't checked them with a pointer on a real screen edge yet.

### Reveal and card timing

With auto-hide on, the dock shows a 6 × 72 DIP handle centered on the rail's resting position. The handle reveals the rail before a card opens. Moving between rows switches cards immediately once a card is open.

```mermaid
flowchart LR
    Handle["Edge handle"] -->|"60 ms on handle or 140 ms in wake zone"| Rail["Rail"]
    Rail -->|"70 ms over a row"| Card["Readout card"]
    Card -->|"320 ms away"| Handle
```

The timing tests use the same pointer states and elapsed times as Javis v0.109.0's intent function. They cover interrupted dwell, moving between rows, and returning to the rail during hide grace. Native pointer delivery, mixed-DPI movement, and updated captures remain open. [Javis reveal timing](https://github.com/Javis603/token-monitor/blob/v0.109.0/src/electron/edgeDock/geometry.js)

### Items

A new dock starts with up to three connected limits, in the order of AI Tool Limits. It follows them until you edit the list. **Items & indicators** shows the items as a small rail with the options of the chosen item beside it. Click **+** for more, and drag an item or press the up and down arrow keys to reorder. **Reset** goes back to the connected limits.

| Item | Rail | Card | Options |
| --- | --- | --- | --- |
| Usage for any Home period | Tokens and cost | The total, the cost, and each tool or model with its tokens, share and bar | Show cost on the rail |
| Live rate | Tokens per second or minute | Both rates, whether it is live, the recent curve, and the rate of each model | Rate, device source |
| Sessions | A count, with the logos of the working tools or the live rate below | Every active session, and recent ones up to six in all, the latest first | Running only, group by tool, what the rail shows |
| Cache hit rate | Today's rate | The rate with its bar, hits and misses, and today's sessions with the most input | None |
| A part of the computer, or all devices | Its mark in a ring of how busy it is, or how many devices there are | The last minute, average and peak, and for processor, memory and disk the two busiest programs. **All devices** has one row for each | None. Only while the [system monitor](SYSTEM_MONITOR.md) is on |
| Limits for a provider | Its mark in a ring of what is left, and the percentage | The plan, when it was read, each window with its reset and history, credits and resets, up to three sessions, and usage | Quota window, rail value for Codex, usage, sessions |

A session takes two lines. The first has the logo of the tool with its state, the title and the tokens. The second has the model with its effort, the subagents, the age, and the context meter or the minutes left in the prompt cache. A green dot is running, an orange mark waits for an answer, and a check has finished. The rows come from the same readings as Home, with sessions of this month and ones that have no usage yet. Codex subagents count toward the session that started them. With session titles turned off, a row shows its project or the start of its ID.

With the main window hidden, the app reads the sessions for the dock only while a rail with a limits, sessions or cache item is on the screen. It reads them when the rail opens and after a usage scan. While Claude Code, a new Codex session or a session of T3 Code is working or waiting, it also looks every 20 seconds, because such a state ends after 30 seconds without a new sign. Nothing is read for a folded dock, behind a full-screen app, or while the computer is locked or the displays are off.

Click **Tools** or **Models** in a usage card to switch its list. Each dock keeps that choice until the app closes. Click the figure in the live rate card to change between tokens per second and per minute, which also changes the rail.

**Quota window** lists the windows the accounts of that provider have now. A chosen window that is gone stays in the list as **Selected window unavailable**. **+** offers every provider that is on in AI Tool Limits, also before its first reading.

Percentages follow the Used or Remaining choice in AI Tool Limits, and the card says which one it is. The ring always shows what is left. A thin arc turns inside it while a session of that tool is running. An orange circle that fades and comes back takes its place while one waits for an answer. For tools whose logs do not say what a session does, a session counts as running for ten minutes after its last use, as in the Sessions list. Both rest while the computer is locked or the displays are off. The arc makes ten steps a second and the circle about three, only while the rail is on the screen. They stand still when animations are off in Windows. **Rail value** chooses between the current Codex account and the one with the least left. Only the selected Codex profile is read, so both show the same number for now. Other providers show the one with the least left. Adding a limits item never starts a provider request. It shows `--` until the app has a reading.

A quota row takes 70 DIPs and any other row 56. They shrink to 54 and 48 to fit a long rail. After that the rail scrolls with the mouse wheel, and dots mark the end with more items. Along the top and bottom the rail is 78 DIPs high. Beside a rail longer than three rows, the card sits next to its item.

**Quota history** opens the history of a quota in its card on hover, on click, or never. [Saved history](WINDOWS_QUOTA_HISTORY.md)

Docks saved by an earlier version keep Today, Sessions and Quota in their order. I skip items from a newer version that this one doesn't know. The next edit saves the list without them and copies the original file beside it with `.newer-1` in its name. Tests cover up to 24 items from 100% to 300% scaling and draw the rail and every card off screen. I haven't scrolled or edited the rail with a pointer on a real desktop yet.

The Javis v0.109.0 reorder function and Rust setting keep unnamed items at the end and skip duplicate and unknown items. On two extended displays at 100%, an earlier generated replay kept Quota, Today, and Sessions in that order while Today refreshed from 400 to 660 with Home hidden. I updated the replay for the item list but haven't run it again. [Focused replay](../benchmarks/windows_edge_dock.py)

Direct pointer movement, native keyboard control of the editor, and the paired window captures remain open.

## Earlier Windows display results

I tested one active display and two extended displays on the same Windows desktop. Each panel was 2560 × 1440 at 100% scaling. The dock stayed within the usable screen area and preserved focus in all seven scripted placement cases. With the main window hidden, every case picked up a new Claude Code turn and moved from 400 tokens and $0.003 USD to 660 tokens and $0.00476 USD. The cards also showed two recent sessions and both local Codex quota windows.

| Setup | Placement cases | Hover reveal | Collapse after leaving |
| --- | ---: | ---: | ---: |
| One active display | 3/3 | 131 ms | 323 ms |
| Two extended displays | 4/4 | 142 ms | 327 ms |

I took one pointer timing sample per setup, from the native pointer event to the dock window placement. Javis configures 140 ms to reveal and 320 ms to collapse. I also saved the second display in Settings, switched Windows to one active display, and verified the dock moved to the primary display. When I restored the original extended layout, the dock returned to the saved display. [Focused replay and pointer data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_edge_dock_results.json)

```powershell
uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_edge_dock.py electron --output "$env:TEMP\edge-dock-javis.json"
uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_edge_dock.py rust --display-count 2 --output "$env:TEMP\edge-dock-rust.json"
```

Use `--display-count 1` for a single active display and `--secondary-display` if Windows uses a different display name for the extended display.

## Code cleanup

I scanned the 29 Rust source files already in the build. The dock and tray now share the same quota observation and remaining-window formatter. They use one local quota reader even when both surfaces are enabled. The dock also uses the saved Windows appearance, current usage and pricing reports, and the existing settings writer. The dock window is created only when enabled.

## Large Windows replay

I repeated the 3,160-session replay on Windows build 26300 using the same pinned Tokscale scanner. Today totals matched at all 16 live updates in each app. Rust also checked Yesterday, This Month, and Last 30 Days. The large replay used the default settings with the Edge Dock off. The monitor checks above ran with it enabled.

| Measure per app | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today, median of 8 | 4.55 s | 3.33 s |
| Existing profile to Today, median of 8 | 1.73 s | 0.23 s |
| New turn to Today, median of 16 | 2.63 s | 1.94 s |
| Fresh profile to history, median of 8 | — | 9.97 s |
| Existing profile to history, median of 8 | — | 0.23 s |
| Private memory, open, median of 2 runs | 747 MiB | 123 MiB |
| Private memory, hidden, median of 2 runs | 594 MiB | 126 MiB |
| Open CPU, both 20-second samples | 0.188 / 0.188 CPU-s/min | 0.141 / 0.141 CPU-s/min |
| Hidden CPU, both 20-second samples | 0.941 / 1.129 CPU-s/min | 5.035 / 5.610 CPU-s/min |

Open memory includes the whole app process tree with the Javis dashboard or Rust Home visible. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_edge_dock_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_edge_dock_rust_results.json) · [Replay setup](../benchmarks/README.md#repeat-the-replay)
