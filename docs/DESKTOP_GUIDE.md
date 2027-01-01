# Desktop guide

Setup, settings and builds for Token Monitor Rust on Windows, macOS and Linux. [Overview](../README.md) · [All features](README.md) · [Download](https://github.com/The-Minion-oOo/token-monitor-rust/releases)

## Try the Windows preview

Extract the whole ZIP, keep `tokscale.exe` beside `token-monitor-rust.exe`, and open the app. The window opens where you left it, and the **Token Monitor Rust** tray icon brings it back. The ZIP is portable and unsigned. [Setup, upgrades, and checksum](WINDOWS_PORTABLE.md)

A new installation opens with a short setup. It shows the AI tools it finds and lets you choose where the app appears, its look, the collection interval and the currency. You can skip it and change everything in Settings later. An update doesn't open it. **Settings → General → Advanced → Replay setup** shows it again. [How it compares with Javis](DESKTOP_PARITY.md#first-setup)

The Windows build shows usage history and estimated costs, including per-model breakdowns. You can pair the Android companion from Windows Settings. Pairing and reconnect were verified in an Android emulator. The physical-phone check is pending. [Usage history](WINDOWS_HISTORY.md) · [Preview 4 benchmark](WINDOWS_PREVIEW_4.md)

## What you can try

This guide describes Preview 7 and the current source.

- **Watch your year.** The **Recap** tab of the Dashboard tells a year of usage as a short animation, with a card to save or copy and a video to save. [Yearly recap](WINDOWS_RECAP.md)
- **Explore your usage.** Filter sessions by date and tool, find a title, and inspect the recorded replies. Review daily trends, projects, models, and streaks. [Sessions](WINDOWS_SESSIONS_VISUAL.md) · [Dashboard](WINDOWS_DASHBOARD.md) · [Projects and Activity](WINDOWS_MATCHED_PARITY.md#projects-and-activity-navigation)
- **Arrange Home.** Open **Settings → Main** to choose the sections, their order and how many rows they show. **Tools** and **Devices** start hidden on a new profile. **Subscriptions** appears once you save a plan or top-up. [Home sections](WINDOWS_MATCHED_PARITY.md#windows-home-sections)
- **Hide session titles.** Turn off **Show session titles** under **Settings → Main → Sessions**. Titles then stay out of every view and search, and this computer stops sending them to a Hub. Titles a Hub already has stay there until you remove them. [Session settings](WINDOWS_SESSIONS.md)
- **Keep an eye on limits.** The **Limits** page shows what is left and when it resets for each provider you turn on. Hover over a meter to see its last 14 days. With a Hub, the limits of all your devices show up together. The Hub sends them to the Android app too. I haven’t checked them on a phone yet. [Limits of every device](WINDOWS_HUB_DEVICES.md#limits-of-every-device) · [Codex](WINDOWS_CODEX_LIMITS.md) · [Claude Code](WINDOWS_CLAUDE_LIMITS.md) · [Other providers](WINDOWS_TOOL_QUOTAS.md) · [Limit history](WINDOWS_QUOTA_HISTORY.md)
- **Look at the community leaderboard.** Choose **Leaderboard** under **Settings → Main** and turn on **Show in switcher**. The view and the Dashboard tab show who uses how many tokens, with a page for each person. Search for someone, follow people, or mark your own account with **This is me**. The app only reads the public ranking from `leaderboard.javis-ai.com` and pictures from GitHub, while the page is open. It has no sign-in and sends nothing about your usage.
- **See how busy the computer is.** Turn on **System monitor** under **Settings → General → Experimental features**. The Dashboard then has a **System** page, and Home and the Edge Dock can show parts of it. Other devices only appear once you share their totals with your Hub. [System monitor](SYSTEM_MONITOR.md)
- **Let a phone find this computer again.** The Hub can prove who it is at a new home address before the phone sends the secret. The Android app asks for it since v0.118.0 r1. [New address](ANDROID_HUB.md#when-the-computer-gets-a-new-address)
- **Pair a phone with a QR code.** While the app hosts a Hub, **Allow my phone to connect** opens it on the home network and Tailscale together, and **Show code** shows the code. The addresses to type are beside it under **Manual entry**. The Android app can scan it since v0.118.0 r1. [Pairing](ANDROID_HUB.md#pair-from-windows-settings)
- **Share your subscriptions.** Record what you pay and see what the usage would have cost. Devices on a Hub can share one list, and the app asks before it does. [Subscriptions](WINDOWS_SUBSCRIPTIONS.md)
- **Count tools inside WSL.** On Windows, open **Settings → Collection** and turn on **Scan tools inside WSL**. It starts off and reads only distributions that are running. Leave it off if a headless agent already collects from that distribution, or its usage counts twice. [WSL usage and its limits](WINDOWS_WSL_USAGE.md)
- **Count ChatGPT tasks.** **Settings → Collection → Codex Work** can count the tasks that ChatGPT runs on this computer and the Codex cloud tasks you start here. Both switches are experimental and start off, because they connect to OpenAI with your Codex sign-in. [What is sent and what counts](WINDOWS_COLLECTION.md#tasks-from-chatgpt)
- **Count Cursor.** Read export files or sync the usage with a saved session token. The sync starts off, and I haven’t tried it with a real account yet. [Cursor usage](WINDOWS_CURSOR_EXPORTS.md)
- **Switch the account of Codex.** Add your Codex accounts under **Settings → AI Tool Limits → Codex**. Then point at one on the Limits page or the Edge Dock card and choose **Switch**, or pick it in the tray menu. The account Codex had stays in the list. I haven’t tried it with real accounts yet. [Codex accounts](WINDOWS_CODEX_PROFILES.md)
- **Switch the account of the Antigravity CLI.** Add Google accounts under **Settings → AI Tool Limits → Antigravity**. The installed `agy` opens the sign-in page itself. Then choose **Switch** beside an account, as with Codex. I haven’t tried it with real accounts yet. [Antigravity accounts](WINDOWS_TOOL_QUOTAS.md#several-antigravity-accounts)
- **Count the Antigravity editor.** **Settings → Collection → Antigravity usage** can ask the open editor for sessions that only it can read. It starts off and stays on your computer. [Antigravity](WINDOWS_IDE_SOURCES.md#sessions-from-the-antigravity-editor)
- **Set up your desktop.** Adjust the Home layout, live token rate, theme, and tray readouts. Check usage from the Edge Dock or bubble, open the window with a shortcut, or start the app at sign-in. [Windows Home](WINDOWS_HOME.md) · [Windows Settings](WINDOWS_SETTINGS_LIMITS_VISUAL.md) · [Tray](WINDOWS_TRAY_READOUTS.md) · [Edge Dock](WINDOWS_EDGE_DOCK.md) · [Floating bubble](WINDOWS_FLOATING_BUBBLE.md) · [Shortcuts and sign-in](WINDOWS_SHORTCUTS.md)
- **Keep the Edge Dock open.** The optional dock shows Today’s usage, sessions and limits along any of the four edges of the selected display, or of every display. It can stay expanded, auto-hide, or auto-hide when the active app is fullscreen. On Windows 11 and macOS it can have blurred glass behind it. [Edge Dock](WINDOWS_EDGE_DOCK.md)
- **See if a provider has problems.** Turn on **Provider status** in Settings to check public status pages. Choose which providers to show and use **Check now** or set a refresh interval. Scheduled checks run while the Status page is open.
- **Show your usage in Discord.** Open **Settings → General → Integrations**. Enter the application ID for a Discord app you registered. Preview Today’s local token total and optionally include the most-used tool and estimated cost. **Include running time and app link** adds how long the app has been running and a button to its GitHub page. In a new profile it is on, as are the tool and the cost. Nothing is published until you turn on sharing. **Share usage with Discord** starts publishing through the running Discord client. Turning it off clears the activity.
- **Keep a narrow window at the side of the screen.** Drag the window by its whole top part, down to the total. In a narrow window the date tabs stay in the title, and the window buttons appear when you point at the top right corner.
- **Hear about new releases.** **Settings → General → App updates** can ask GitHub for the list of releases every two hours. It sends no usage or settings and downloads nothing. It stays off until you turn it on there or in the first setup. The notice lists what every version since yours brought.
- **Choose a desktop language.** Open **Settings → General → Interface language**. Choose **Auto (system)** to follow your desktop preference.
- **Read titles in any script.** On Windows the app uses Consolas and Segoe UI from your computer. For other scripts and emoji it opens an installed font when a title needs it. Hack is built in for a computer without those fonts, and small Chinese, Japanese and Korean fonts cover the app’s own translations. Emoji have one color, and Arabic and Hebrew titles of several words show their words from left to right. [Fonts and examples](WINDOWS_MATCHED_PARITY.md#windows-settings-look)
- **Know when a week starts.** **This Week** starts on Monday while the computer hosts a Hub or is connected to one. Otherwise it follows the first display language of the system. [Week and date ranges](WINDOWS_MODEL_TRENDS.md)
- **Try an import from Token Monitor.** Open **Import from Token Monitor** under **Import** in Settings. Preview the display settings, subscriptions and archived daily tokens, then create a separate Rust profile to view **Imported daily usage**. Live usage is still collected from the tools’ own logs.
- **Manage usage and costs.** Choose which local folders to scan, set model prices and display currency, and save CSV or JSON exports manually or on a schedule. [Collection](WINDOWS_COLLECTION.md) · [Model pricing](WINDOWS_MODEL_PRICING.md) · [Display currency](WINDOWS_DISPLAY_CURRENCY.md) · [Manual exports](WINDOWS_MANUAL_EXPORTS.md) · [Scheduled exports](WINDOWS_SCHEDULED_EXPORTS.md)
- **Turn on a plugin.** **Settings → Plugins** has a switch for Quota alerts, OpenAI API Credits and Model Intelligence. They are built in and off at first. Model Intelligence adds a page to the Dashboard that compares models by score and price. It asks before it looks for newer scores online or uses your totals. Community plugins can’t be added. [What works and why](PLUGIN_COMPATIBILITY.md)
- **Run the Hub separately.** Start a console Hub on Linux or Windows. Connect the desktop app or use the headless agent to collect usage on another machine. `token-monitor-agent` has its own setup and a dashboard for the terminal. [Standalone Hub](STANDALONE_HUB.md) · [Headless agent](HEADLESS_AGENT.md)

[Home activity and daily trend](assets/windows-home-activity/rust-home-activity-wide.jpg) · [Matched Windows captures and remaining visual gaps](WINDOWS_MATCHED_PARITY.md)

[Trends, projects, and activity screenshots](WINDOWS_VISUAL_PASS.md) · [Separate Dashboard Trends](WINDOWS_MATCHED_PARITY.md#dashboard-trends-toolbar)

[Desktop workflow parity and remaining checks](DESKTOP_PARITY.md)

## Build the macOS app

On macOS 15 with Apple silicon or Intel, run `bash scripts/packaging/macos-app.sh` from the repository. Extract the ZIP from `dist` and open **Token Monitor Rust.app**. The bundle includes the pinned Tokscale scanner. [macOS checklist](PARITY_CHECKLIST.md#14-macos-desktop)

The macOS app has the pages and settings of the Windows app. It keeps its files in `~/Library/Application Support/Token Monitor Rust`. A profile from Preview 6 or earlier stays, and the app takes over its history, language, theme, zoom, Notch Panel, plugins and subscriptions on the first start. These parts are different on a Mac:

- **Window background.** **System** shows the frosted glass of macOS. **Transparent** shows what is behind the window.
- **Menu bar.** The icon opens the window below it, and a right click opens the menu. **Hide taskbar icon** takes the app out of the Dock.
- **Launch at login.** macOS can ask you to allow it under Login Items in System Settings.
- **Notch Panel.** Turn it on under **Settings → Window**. It shows running and waiting Codex sessions at the top of the screen. **Auto** uses the camera housing where there is one and a pill elsewhere.
- **Widgets.** On macOS 14 or later, a signed build can share local usage with the small, medium and large widgets. Turn on **Share usage with the widgets** under **Settings → Window**, then add **Token Monitor Rust** from the widget gallery. To build with sharing, set `TOKEN_MONITOR_MAC_SIGN_IDENTITY` to your macOS signing identity before you run the packaging script. [macOS app groups](https://developer.apple.com/documentation/xcode/accessing-app-group-containers)
- **iCloud Drive.** Under **Settings → Multi-device Sync**, choose the same folder in iCloud Drive on each Mac and turn on **Sync usage between Macs**. The card shows the combined totals. **Sync subscriptions between Macs** is a choice of its own and starts off. Turning off sync leaves what was last shared in the folder. [How the subscriptions are shared](DESKTOP_PARITY.md#subscriptions-in-icloud-drive)

## Build the Linux app

On Ubuntu 24.04 x64, install `binutils`, `desktop-file-utils`, `librsvg2-bin`, and `squashfs-tools`, then run `bash scripts/packaging/linux-appimage.sh`. The AppImage and SHA-256 file go into `dist`. Run `sha256sum --check *.AppImage.sha256` in that folder, make the AppImage executable with `chmod +x`, and open it. The AppImage uses its bundled Tokscale by default. On a system without FUSE, run it with `--appimage-extract-and-run` as the first argument. [AppImage launch options](https://docs.appimage.org/user-guide/run-appimages.html)

On Linux x64, build the desktop app with `cargo build --release --locked --features linux-desktop --bin token-monitor-rust`. Make the pinned Linux Tokscale binary executable, then run `target/release/token-monitor-rust --scanner /path/to/tokscale`. With `tokscale` on `PATH`, you can omit `--scanner`. [Pinned Tokscale release](https://github.com/Javis603/tokscale/releases/tag/token-monitor-cd0294aa)

The Linux app has the pages and settings of the Windows app. It keeps its files under `$XDG_STATE_HOME/token-monitor-rust` or `~/.local/state/token-monitor-rust`. A profile from Preview 6 or earlier stays, and the app takes over its history, language, theme, zoom and plugins on the first start. A Hub from the earlier app has to be connected again. [Linux desktop checklist](PARITY_CHECKLIST.md#15-linux-desktop)

These parts depend on the desktop:

- **Window background.** It is transparent or solid, because Linux desktops have no common blur.
- **Tray.** The icon needs a panel with StatusNotifier support. Without one the window can’t be hidden, so it never gets lost.
- **X11 and Wayland.** The app uses X11 where the desktop has it, also inside a Wayland session. The Edge Dock, the floating bubble, the saved window position, **Hide taskbar icon** and the global shortcut need it. In a session with only Wayland, these are missing, and the window is minimized instead of hidden to the tray.
- **Launch at login.** It adds an entry for your desktop. If you move the AppImage, open it once from its new place, and the entry follows. Starting from that entry requires FUSE. [XDG autostart](https://specifications.freedesktop.org/autostart/latest/)
- **Saved keys.** They need a keyring with the Secret Service, such as GNOME Keyring or KWallet.

## License

Token Monitor Rust is licensed under the [GNU AGPL, version 3 only](../LICENSE). Packages built from this version include the license, and `THIRD-PARTY-NOTICES.txt` lists the licenses of the fonts, icons and libraries. On Windows, **Settings → General** names the license and links to the source.
