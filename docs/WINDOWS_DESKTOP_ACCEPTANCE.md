# Windows desktop acceptance

I checked keyboard navigation, Windows Narrator, and the Edge Dock and floating bubble on a Windows 11 desktop with two physical 2560 × 1440 displays. I used a separate profile with synthetic Codex and Claude Code logs.

The Light comparison uses separate generated profiles at 100% scaling and shows the blue Rust icon in the main window and Dashboard. [Matched Javis v0.114.0 captures](WINDOWS_MATCHED_PARITY.md#windows-light-comparison-with-v01140)

## Keyboard and screen reader

- Tab moved through Home to Sessions. Enter opened the search field, and Enter on the Codex result moved focus to **Close details**. Closing the details put focus back on that result.
- In Settings, Space toggled **Activity calendar**. Enter saved the layout and moved focus to **Default usage range**. The profile saved the new layout.
- Windows Narrator’s speech recap included **Search sessions**, its edit role, **Clear**, the tool and date filters, and the Codex session result. I checked speech on an earlier build of this change and retested keyboard focus on the replayed build.
- The Edge Dock hover cards and floating bubble are pointer controls. **Home**, **Sessions**, and **Settings → Window → Edge Dock** expose the dock’s usage, recent sessions, and local Codex quota through labeled controls and text. The global shortcut opens Home without using the bubble.

![Current session detail with keyboard focus on its breadcrumb.](assets/windows-final-codex-replies.jpg)

[Earlier window capture](assets/windows-sessions-keyboard.jpg)

The current Sessions check verified keyboard focus into the detail view and back onto the same filtered result. [Current Sessions check](WINDOWS_SESSIONS_VISUAL.md) · [Original acceptance capture with focus on Close details](assets/windows-desktop-acceptance.jpg)

## Displays and fullscreen

| Display setup | Edge Dock | Floating bubble |
| --- | ---: | ---: |
| Extended, both at 100%, overlays on Monitor 2 | 74 × 174 px | 78 × 34 px |
| Extended, 100% + 125%, overlays on Monitor 2 | 93 × 218 px | 98 × 43 px |
| Only Monitor 1 active at 100% | 74 × 174 px | 78 × 34 px |

With two displays, fullscreen on Monitor 1 left the overlays on Monitor 2 visible. Fullscreen on Monitor 2 hid both overlays, and they stayed hidden when focus moved back to Monitor 1. They returned when the window returned to its normal size. An ordinary maximized window left both visible. With only Monitor 1 active, both overlays moved there, hid for fullscreen, and returned on exit. The tested fullscreen hide and show transitions preserved foreground focus.

The overlay bounds returned to Monitor 2 when I restored the extended setup and returned to their original size when I restored its scale. Both overlays also reported a fullscreen hide during display reconfiguration. Focusing a normal window on the target display cleared the suppression during the mixed-scale test. [Placement and visibility events](../benchmarks/windows_desktop_acceptance_results.json)

## Large Windows replay

I replayed the same 3,160-session workload in Javis v0.108.0 and Rust on Windows build 26300 with the same Tokscale executable. Each app ran eight fresh-profile starts, eight existing-profile starts, and two live runs of eight alternating Codex and Claude Code turns. Both apps reached the same Today totals at every live update. The Rust run also checked the totals for Yesterday, This Month, and Last 30 Days. The replay used the default settings with both overlays off.

| Measure per app | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today, median of 8 | 4.52 s | 3.42 s |
| Existing profile to Today, median of 8 | 1.72 s | 0.23 s |
| New turn to Today, median of 16 | 2.66 s | 1.96 s |
| Fresh profile to history, median of 8 | — | 10.42 s |
| Existing profile to history, median of 8 | — | 0.23 s |
| Private memory, open, median of 2 runs | 769 MiB | 122 MiB |
| Private memory, hidden, median of 2 runs | 631 MiB | 124 MiB |
| Open CPU, both 20-second samples | 0.141 / 0.612 CPU-s/min | 0.000 / 0.235 CPU-s/min |
| Hidden CPU, both 20-second samples | 2.772 / 0.565 CPU-s/min | 5.262 / 5.163 CPU-s/min |

Today readiness uses visible text in Javis and the corresponding render event in Rust. Private memory includes the app and its child processes. The CPU rows show each of the two 20-second samples, expressed in CPU-seconds per minute. [Javis run data](../benchmarks/windows_desktop_acceptance_electron_results.json) · [Rust run data](../benchmarks/windows_desktop_acceptance_rust_results.json) · [Replay setup](WINDOWS_PORTABLE_BENCHMARK.md#repeat-the-replay)
