# Windows Settings and Codex Limits visual pass

[Windows Light comparison with Javis v0.114.0](WINDOWS_MATCHED_PARITY.md#windows-light-comparison-with-v01140) · [Settings sections](WINDOWS_MATCHED_PARITY.md#windows-settings-sections) · [Codex Limits states](WINDOWS_MATCHED_PARITY.md#windows-codex-limits-states) · [Earlier Windows comparison and replay](WINDOWS_FINAL_VISUAL.md)

I compared both apps at 760 × 700 and 100% scaling. Settings now uses one expandable section list above the usage total. The footer returns to the view that opened Settings. The existing controls sit under General, Main, Window, Appearance, Collection, AI Tool Limits, and Multi-device Sync.

I saved Light, Largest text, and a manual rate of 0.9 EUR per USD in an isolated profile, then restarted on that profile. The theme, text size, and rate carried over. Home showed the same 290 tokens and the converted cost. I also opened the saved synthetic Codex model and checked that its name and rates stayed visible.

![Earlier Windows Settings with the section list and 290 generated tokens.](assets/windows-settings-dark.jpg)

[Light Settings after restart](assets/windows-settings-light.jpg) · [Current Appearance](assets/windows-matched/settings-panel-tint-rust-light.jpg) · [Earlier Appearance](assets/windows-settings-appearance.jpg) · [Display currency](assets/windows-matched/main-currency-rust.jpg)

Turn on **Show compact token total** in Appearance to display an estimate beside the exact count. Counts below the first selected unit show the exact value alone. [Matched Home captures](WINDOWS_MATCHED_PARITY.md#windows-compact-token-total)

Choose **Windows Glass Style** in Appearance. Dashboard follows the main window when its background is set to **Inherit from app**. [Matched Windows glass styles](WINDOWS_MATCHED_PARITY.md#windows-glass-styles)

Choose **System** or **Transparent** under **Glass Backdrop**. System restores the saved Windows Glass Style. Transparent keeps the window tint without system blur. [Matched Windows captures](WINDOWS_MATCHED_PARITY.md#windows-glass-backdrop-setting)

Use **Glass** to set the tint for System and Transparent. Dashboard follows the saved value on translucent backgrounds. Solid and the Windows accessibility fallback stay opaque. [Matched Glass tint captures](WINDOWS_MATCHED_PARITY.md#windows-glass-tint)

Use **Depth** to strengthen dividers and control edges. It shares the saved divider setting with Dashboard and keeps the Glass tint separate. [Matched Windows Depth captures](WINDOWS_MATCHED_PARITY.md#windows-depth)

Choose a PNG or JPEG under **Background image**. The app keeps a copy in its profile. **Image opacity** stays separate from Glass. **Remove image** clears the profile copy. [Matched background image captures](WINDOWS_MATCHED_PARITY.md#windows-background-image) · [Native picker and fallback checks](WINDOWS_MATCHED_PARITY.md#native-windows-background-image-checks)

**General** contains language, sign-in, Discord Rich Presence, and the build version. Record the show or hide shortcut in **Window → Main Window**. Edge Dock, Floating bubble, and Tray each have their own tab. [Matched General captures](WINDOWS_MATCHED_PARITY.md#windows-general-and-window-shortcuts) · [Matched Window tabs](WINDOWS_MATCHED_PARITY.md#windows-surface-settings-tabs)

In **Settings → Main → View switcher**, drag a shown view or use the arrow keys on its reorder handle. Select a view to show or hide it. [Matched Main view controls](WINDOWS_MATCHED_PARITY.md#windows-view-switcher)

Select **Models** in that Settings list to choose how the Models view ranks its rows, by **Tokens** or **Cost**. Home keeps token order. [Model ranking results](WINDOWS_MATCHED_PARITY.md#windows-main-model-ranking)

Choose **Default middle date tab** in **Settings → Main** to change the middle tab on the widget. **Default usage range** still sets the starting view. The middle tab control is hidden while a custom date order is active. Dashboard follows the widget's tabs when **Follow main app** is on. [Middle date tab comparison](WINDOWS_MATCHED_PARITY.md#windows-main-middle-date-tab)

Choose **All Time** or **Last 12 Months** under **Settings → Main → Active days**. The Home calendar still covers the last 12 months. All Time counts active dates from verified usage and retained history, with a rolling count while the lifetime result is unavailable. [Active days comparison](WINDOWS_MATCHED_PARITY.md#windows-home-active-days)

Choose **Cost** or **Tokens** under **Settings → Main → Heatmap color**. The separate Dashboard follows that choice until you change the Dashboard's own activity metric. [Heatmap color comparison](WINDOWS_MATCHED_PARITY.md#windows-home-heatmap-color)

Codex Limits shows the day, month, and all-time usage choices above the provider panel. The session and weekly meters sit side by side when they fit. Named quotas span the row. The percentages describe how much is left unless **Bars show** is set to **Used**. Each reset countdown has the exact local time on hover.

![Earlier Codex Limits with the session, weekly, and named model bars.](assets/windows-codex-limits-dark.jpg)

[Light Codex Limits](assets/windows-codex-limits-light.jpg) · [Settings and pairing](ANDROID_HUB.md#pair-from-windows-settings)

The Windows comparison still covers native window chrome, glass, and remaining layout differences. Other quota providers, account controls, subscriptions, and plugins have their own steps. [Parity checklist](PARITY_CHECKLIST.md#windows-visual-parity-open)

## Quota replay

I sent the same synthetic App Server responses to Rust and Javis v0.108.0’s Codex provider code. The initial remaining values were 65%, 80%, and 84%, with the same reset timestamps. I also checked the reset boundary, a weekly-only reply without a reset time, an empty reply, a failed refresh, and quitting during a hung request. The Rust unit test checks that the reading is stale at five minutes.

[Raw quota results](../benchmarks/windows_settings_limits_quota_results.json) · [Capture and profile checks](../benchmarks/windows_settings_limits_capture_results.json)

## Large Windows replay

I used the 3,160-session fixture on Windows build 26300 and used the same Tokscale executable in both apps. Each app completed eight fresh starts, eight existing-profile starts, and two sets of eight live turns. All 16 Today totals matched. The Rust run also checked Yesterday, This Month, and Last 30 Days.

| Measure per app | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today, median of 8 | 5.09 s | 3.35 s |
| Existing profile to Today, median of 8 | 2.04 s | 0.22 s |
| New turn to Today, median of 16 | 2.68 s | 1.95 s |
| Fresh profile to history, median of 8 | — | 10.14 s |
| Existing profile to history, median of 8 | — | 0.21 s |
| Private memory, open, median of 2 runs | 741 MiB | 131 MiB |
| Private memory, hidden, median of 2 runs | 607 MiB | 132 MiB |
| Open CPU, both 20-second samples | 0.800 / 0.611 CPU-s/min | 0.000 / 0.000 CPU-s/min |
| Hidden CPU, both 20-second samples | 1.602 / 1.036 CPU-s/min | 5.086 / 6.342 CPU-s/min |

Today readiness uses visible text in Javis and the matching render event in Rust. The open-window samples use Javis Dashboard and Rust Home. Private memory includes each app and its child processes. CPU rows show both 20-second samples. [Javis run data](../benchmarks/windows_settings_limits_electron_results.json) · [Rust run data](../benchmarks/windows_settings_limits_rust_results.json) · [Replay setup](WINDOWS_PORTABLE_BENCHMARK.md#repeat-the-replay)
