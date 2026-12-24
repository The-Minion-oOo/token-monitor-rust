# Token Monitor Rust

Track Codex and Claude Code token usage and estimated costs from the Windows tray. Pair the optional Hub with the Android companion to check the same totals on your phone.

**[Download Desktop Preview 5](https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag/v0.1.0-preview.5)** · [Windows setup](docs/WINDOWS_PORTABLE.md) · [Desktop packages](docs/DESKTOP_PACKAGES.md) · [Android pairing](docs/ANDROID_HUB.md#pair-from-windows-settings) · [Parity checklist](docs/PARITY_CHECKLIST.md)

## Try the Windows preview

Extract the whole ZIP, keep `tokscale.exe` beside `token-monitor-rust.exe`, and open the app. Use the **Token Monitor Rust** tray icon to check usage. The ZIP is portable and unsigned. [Setup, upgrades, and checksum](docs/WINDOWS_PORTABLE.md)

The Windows build shows usage history and estimated costs, including per-model breakdowns for Today, This Month, and All Time. You can pair the Android companion from Windows Settings. Pairing and reconnect were verified in an Android emulator. The physical-phone check is pending. [Usage history](docs/WINDOWS_HISTORY.md) · [Preview 4 benchmark](docs/WINDOWS_PREVIEW_4.md)

## What you can try

- **Explore your usage.** Filter sessions by date and tool, find a title, and inspect the recorded replies. Review daily trends, projects, models, and streaks. [Sessions](docs/WINDOWS_SESSIONS_VISUAL.md) · [Dashboard](docs/WINDOWS_DASHBOARD.md) · [Projects and Activity](docs/WINDOWS_MATCHED_PARITY.md#projects-and-activity-navigation)
- **Set up your desktop.** Adjust the Home layout, live token rate, theme, and tray readouts. Check usage from the Edge Dock or bubble, open the window with a shortcut, or start in the tray at sign-in. [Windows Home](docs/WINDOWS_HOME.md) · [Windows Settings](docs/WINDOWS_SETTINGS_LIMITS_VISUAL.md) · [Tray](docs/WINDOWS_TRAY_READOUTS.md) · [Edge Dock](docs/WINDOWS_EDGE_DOCK.md) · [Floating bubble](docs/WINDOWS_FLOATING_BUBBLE.md) · [Shortcuts and sign-in](docs/WINDOWS_SHORTCUTS.md)
- **Choose a desktop language.** Open **Settings → General → Interface language** in the current Windows build. Preview 5, macOS, and Linux use **Settings → Language**. Choose **System language** to follow your desktop preference. Some pages, dialogs, and system menus are still in English.
- **Try an import from Token Monitor.** Open **Import from Token Monitor** in Settings. On Windows it’s under **Import**. Preview the language, display size, and archived daily tokens, then create a separate Rust profile to view **Imported daily usage**. Live usage is still collected from the tools’ own logs.
- **Manage usage and costs.** Choose which local folders to scan, set model prices and display currency, and save CSV or JSON exports manually or on a schedule. [Collection](docs/WINDOWS_COLLECTION.md) · [Model pricing](docs/WINDOWS_MODEL_PRICING.md) · [Display currency](docs/WINDOWS_DISPLAY_CURRENCY.md) · [Manual exports](docs/WINDOWS_MANUAL_EXPORTS.md) · [Scheduled exports](docs/WINDOWS_SCHEDULED_EXPORTS.md)
- **Run the Hub separately.** Start a console Hub on Linux or Windows. Connect the desktop app or use the headless agent to collect usage on another machine. [Standalone Hub](docs/STANDALONE_HUB.md) · [Headless agent](docs/HEADLESS_AGENT.md)


[Home activity and daily trend](docs/assets/windows-home-activity/rust-home-activity-wide.jpg) · [Matched Windows captures and remaining visual gaps](docs/WINDOWS_MATCHED_PARITY.md)

[Trends, projects, and activity screenshots](docs/WINDOWS_VISUAL_PASS.md) · [Separate Dashboard Trends](docs/WINDOWS_MATCHED_PARITY.md#dashboard-trends-toolbar)

[Desktop workflow parity and remaining checks](docs/DESKTOP_PARITY.md)

## Build the macOS app

On macOS 15 with Apple silicon or Intel, run `bash scripts/packaging/macos-app.sh` from the repository. Extract the ZIP from `dist` and open **Token Monitor Rust.app**. Use the menu bar item to open Home or Dashboard, refresh usage, or quit.

The macOS build reads local Codex and Claude Code usage for Today, This Month, and All Time. The bundle includes the pinned Tokscale scanner. [macOS checklist](docs/PARITY_CHECKLIST.md#14-macos-desktop)

In **Settings**, choose the theme, zoom, and window mode for Home and Dashboard. Record a show or hide shortcut and choose whether to start with the window hidden. Start at login shows the status reported by macOS.

The optional Notch Panel shows running and waiting Codex sessions. Auto uses the camera housing on a supported Mac display and a pill on displays without one.

The optional Edge Dock shows Today’s usage and estimated cost along either edge of the selected display. It can stay expanded, auto-hide, or auto-hide when the active app is fullscreen. It moves to the primary display if the preferred display disconnects.

Use **Menu bar** and **Floating bubble** in Settings to choose an icon, tokens, cost, or both. Each surface can show Today, This Month, or All Time. Drag the bubble to move it and click it to open Home.

On macOS 14 or later, a signed build can share local usage with the small, medium, and large widgets. Turn on **Share usage with macOS widgets** in Settings, then add **Token Monitor Rust** from the widget gallery. To build with sharing enabled, set `TOKEN_MONITOR_MAC_SIGN_IDENTITY` to your macOS signing identity before running the packaging script. [macOS app groups](https://developer.apple.com/documentation/xcode/accessing-app-group-containers)

In **Settings → iCloud Drive**, choose the same folder in iCloud Drive on each Mac and turn on **Sync usage between Macs**. Home and Dashboard show combined totals alongside the local totals. Each Mac shares its totals and estimated costs. Turning off sync leaves its last shared totals in the selected folder.

On Windows, macOS, and Linux, turn on **Provider status** in Settings to check public status pages. Choose which providers to show and use **Check now** or set a refresh interval. Scheduled checks run while the Status page is open.

In the current Windows build, open **Settings → General → Integrations**. Preview 5, macOS, and Linux use **Settings → Discord**. Enter the application ID for a Discord app you registered. Preview Today’s local token total and optionally include the most-used tool and estimated cost. **Share usage with Discord** starts publishing through the running Discord client. Turning it off clears the activity.

## Build the Linux app

On Ubuntu 24.04 x64, install `binutils`, `desktop-file-utils`, `librsvg2-bin`, and `squashfs-tools`, then run `bash scripts/packaging/linux-appimage.sh`. The AppImage and SHA-256 file go into `dist`. Run `sha256sum --check *.AppImage.sha256` in that folder, make the AppImage executable with `chmod +x`, and open it. The AppImage uses its bundled Tokscale by default. On a system without FUSE, run it with `--appimage-extract-and-run` as the first argument. [AppImage launch options](https://docs.appimage.org/user-guide/run-appimages.html)

On Linux x64, build the desktop app with `cargo build --release --locked --features linux-desktop --bin token-monitor-rust`. Make the pinned Linux Tokscale binary executable, then run `target/release/token-monitor-rust --scanner /path/to/tokscale`. With `tokscale` on `PATH`, you can omit `--scanner`. [Pinned Tokscale release](https://github.com/Javis603/tokscale/releases/tag/token-monitor-f939029b)

The desktop opens on X11 and Wayland. Home and Dashboard read Today, This Month, and All Time from local Codex and Claude Code logs. The scanner cache lives under `$XDG_STATE_HOME/token-monitor-rust` or `~/.local/state/token-monitor-rust`. [Linux desktop checklist](docs/PARITY_CHECKLIST.md#15-linux-desktop)

Desktops with a StatusNotifier tray get Home, Dashboard, Refresh, and Quit actions. On X11, **Hide to tray** is available while the tray is connected. On Wayland, restore the window with the desktop's window controls. Turn on **Start at login** to run the app when you sign in. If you move the AppImage, open it from its new location, then turn **Start at login** off and back on. Starting from the login entry requires FUSE. [XDG autostart](https://specifications.freedesktop.org/autostart/latest/)

In **Settings**, choose the theme and zoom, or save a Hub address and token. The token is stored in the desktop keyring. **Test connection** checks the saved token without sharing usage. Unlock the desktop keyring before saving or testing a token. [Secret Service](https://specifications.freedesktop.org/secret-service/latest/)

## How the preview compares

Preview 5 includes comparisons on Windows, macOS, and Linux. The table below is the earlier Windows Preview 4 replay. [Preview 5 results](https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag/v0.1.0-preview.5)

I compared the published Preview 4 ZIP with Javis’s Token Monitor v0.108.0 on the same Windows machine using the same Tokscale binary and 3,160 generated sessions. Both apps showed the same totals on all 16 live updates.

| Median | Javis v0.108.0 | Rust Preview 4 |
| --- | ---: | ---: |
| Fresh launch to Today | 4.61 s | 3.33 s |
| Saved-profile launch to Today | 1.69 s | 0.21 s |
| New turn to updated total | 2.62 s | 1.92 s |
| Private memory with the window open | 770 MiB | 117 MiB |

Rust used more CPU in both 20-second hidden-window samples. The report includes those readings, sample counts, and raw results. [Preview 4 benchmark](docs/WINDOWS_PREVIEW_4.md)

## Why I started this

I use Javis’s Token Monitor every day and built the Android companion so I could check my usage from my phone. I started this Rust rewrite to keep those workflows and see how startup time, memory, and background CPU compare. Windows is the first target. [Original Token Monitor](https://github.com/Javis603/token-monitor) · [Android companion](https://github.com/The-Minion-oOo/token-monitor-android) · [Roadmap](docs/ROADMAP.md) · [Issues](https://github.com/The-Minion-oOo/token-monitor-rust/issues)
