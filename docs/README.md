# All features

Every feature of Token Monitor Rust, listed by the screen where you find it. Each link opens a page with a summary, the details, a diagram of how it works and the code behind it. New here? Start with the [desktop guide](DESKTOP_GUIDE.md).

**Jump to:** [Main window](#main-window) · [Dashboard](#dashboard) · [Around your desktop](#around-your-desktop) · [Limits and accounts](#limits-and-accounts) · [What gets counted](#what-gets-counted) · [Phone and other computers](#phone-and-other-computers) · [Settings](#settings) · [Find a setting](#find-a-setting) · [Other documents](#other-documents)

The app is the same on Windows, macOS and Linux. Each page says where a system differs. For the whole picture, see [how the app is built](ARCHITECTURE.md).

## Main window

Open it from the tray or menu bar. The button at the bottom switches between the pages.

| Screen | What you see | Page |
| --- | --- | --- |
| Home | Today’s total, tools, models, trend, limits and running sessions | [Home](features/home.md) |
| Tools and Models | Usage and cost of each tool and model | [Tools and models](features/tools-and-models.md) |
| Projects | Usage of each folder you work in | [Projects](features/projects.md) |
| Sessions | Every session, with search, filters and sorting | [Sessions](features/sessions.md) |
| Sessions → a session | Its replies, models, tokens and cost | [Session details](features/session-details.md) |
| Limits | What is left of each limit and when it resets | [Limits](features/limits.md) |
| Devices | Usage of every computer on your Hub | [Devices](features/devices.md) |
| Status | Whether a provider reports problems | [Provider status](features/provider-status.md) |
| Leaderboard | The public community ranking, only to read | [Leaderboard](features/leaderboard.md) |
| Overview, Trends, Subscriptions, Top-ups | Small versions of the Dashboard pages | [Dashboard](#dashboard) |

## Dashboard

A large window of its own. Choose **Dashboard** in the page list of the main window.

| Screen | What you see | Page |
| --- | --- | --- |
| Overview | Totals with devices, projects and sessions, and a drawer with details | [Dashboard](features/dashboard.md) |
| Overview → Live Flow | Usage on its way from devices to projects and sessions | [Live Flow](features/live-flow.md) |
| Trends | Daily use by tool or model | [Trends](features/trends.md) |
| Activity | Calendar, streaks and the year in 3D | [Activity](features/activity.md) |
| Recap | A year as an animation, with a card and a video to save | [Yearly recap](features/recap.md) |
| Subscriptions | Plans, top-ups, and what the usage would have cost | [Subscriptions](features/subscriptions.md) |
| System | Processor, memory, graphics, network and disk | [System monitor](features/system-monitor.md) |
| Model Intelligence | Models compared by score and price | [Model Intelligence](features/model-intelligence.md) |

## Around your desktop

| Where | What you see | Page |
| --- | --- | --- |
| Edge of the screen | A rail with usage, limits and sessions, and a card for each | [Edge Dock](features/edge-dock.md) |
| Anywhere on the screen | A small bubble with the numbers you choose | [Floating bubble](features/floating-bubble.md) |
| Tray or menu bar | An icon with numbers and a menu | [Tray](features/tray.md) |
| The window itself | Its place, pin, shortcut and launch at sign-in | [Main window](features/main-window.md) |
| Notch and widgets, on a Mac | Running sessions at the notch, usage in widgets | [Notch and widgets](features/notch-and-widgets.md) |

## Limits and accounts

| Feature | What it does | Page |
| --- | --- | --- |
| Checks and saved keys | When limits are read, and how keys are kept | [Limit checks](features/limit-checks.md) |
| Codex | Limits of several accounts, and switching between them | [Codex accounts](features/codex-accounts.md) |
| Claude Code | Where its limits come from | [Claude Code limits](features/claude-limits.md) |
| Every other provider | How each one signs in and what it shows | [Other tool limits](features/tool-limits.md) |
| Limit history | The last days of a meter, and the reset forecast | [Limit history](features/limit-history.md) |

## What gets counted

| Feature | What it does | Page |
| --- | --- | --- |
| Collection | Finds and reads the logs of your tools | [Collection](features/collection.md) |
| History and date ranges | Keeps daily totals after logs are gone, up to All Time | [History](features/history.md) |
| Live rate | Tokens per second or minute while a tool works | [Live rate](features/live-rate.md) |
| WSL | Counts tools inside Windows Subsystem for Linux | [WSL](features/wsl.md) |
| Cursor | Reads export files or syncs with a saved session | [Cursor](features/cursor.md) |
| Antigravity | Reads sessions of the open editor | [Antigravity](features/antigravity.md) |
| ChatGPT tasks | Counts ChatGPT and Codex cloud tasks | [ChatGPT tasks](features/chatgpt-tasks.md) |
| Exports | Saves CSV and JSON, by hand or on a schedule | [Exports](features/exports.md) |

Is your tool supported? [Tool coverage](PROVIDER_COVERAGE.md)

## Phone and other computers

| Feature | What it does | Page |
| --- | --- | --- |
| Host a Hub | Lets a phone and other computers read this computer’s usage | [Host a Hub](features/host-a-hub.md) |
| Pair a phone | QR code, manual entry and a new home address | [Pair a phone](features/pair-a-phone.md) |
| Connect to a Hub | Joins this computer to a Hub, and saves several | [Connect to a Hub](features/connect-to-a-hub.md) |
| What is shared | Each kind of data, its switch and its default | [Shared data](features/shared-data.md) |
| iCloud Drive | Totals and subscriptions between Macs, without a Hub | [iCloud sync](features/icloud-sync.md) |
| Hub without a desktop | A Hub for a server | [Standalone Hub](features/standalone-hub.md) |
| Agent for a server | Collects without a window, with a terminal dashboard | [Headless agent](features/headless-agent.md) |

## Settings

| Feature | What it does | Page |
| --- | --- | --- |
| First setup | Four steps on a new installation | [First setup](features/first-setup.md) |
| Appearance | Theme, colors, fonts, glass and motion | [Appearance](features/appearance.md) |
| Language | Seven languages and titles in any script | [Language](features/language.md) |
| Display currency | Shows costs in your currency | [Display currency](features/display-currency.md) |
| Model prices and names | Your own prices and names for models | [Model pricing](features/model-pricing.md) |
| Plugins | Quota alerts and OpenAI API credits | [Plugins](features/plugins.md) |
| Discord | Shows today’s usage on your profile | [Discord](features/discord.md) |
| Network proxy | The way requests leave the computer | [Network proxy](features/network-proxy.md) |
| Updates and support | New releases and a report for a bug | [Updates and support](features/updates-and-support.md) |
| Import | Brings settings and history from Token Monitor | [Import](features/import.md) |

## Find a setting

The sections are in the order of the Settings page.

| Settings section | Pages |
| --- | --- |
| General | [Language](features/language.md) · [Launch at sign-in](features/main-window.md) · [App updates](features/updates-and-support.md) · [Discord](features/discord.md) · [System monitor](features/system-monitor.md) |
| General → Advanced | [Network proxy](features/network-proxy.md) · [Replay setup](features/first-setup.md) · [Support report](features/updates-and-support.md) |
| Main | [Home layout](features/home.md) · [Session titles](features/sessions.md) · [Provider status](features/provider-status.md) · [Leaderboard](features/leaderboard.md) |
| Main → Stats & currency | [Date tabs and start range](features/history.md) · [Display currency](features/display-currency.md) |
| Window | [Main window](features/main-window.md) · [Edge Dock](features/edge-dock.md) · [Floating bubble](features/floating-bubble.md) · [Tray](features/tray.md) · [Notch and widgets](features/notch-and-widgets.md) |
| Appearance | [Appearance](features/appearance.md) · [Live rate](features/live-rate.md) |
| Collection | [Collection](features/collection.md) · [WSL](features/wsl.md) · [Cursor](features/cursor.md) · [Antigravity](features/antigravity.md) · [ChatGPT tasks](features/chatgpt-tasks.md) · [Exports](features/exports.md) |
| Collection → Models and pricing | [Model pricing](features/model-pricing.md) |
| AI Tool Limits | [Limit checks](features/limit-checks.md) · [Codex](features/codex-accounts.md) · [Claude Code](features/claude-limits.md) · [Other tools](features/tool-limits.md) |
| Subscriptions | [Subscriptions](features/subscriptions.md) |
| Multi-device Sync | [Host a Hub](features/host-a-hub.md) · [Pair a phone](features/pair-a-phone.md) · [Connect to a Hub](features/connect-to-a-hub.md) · [Shared data](features/shared-data.md) · [iCloud sync](features/icloud-sync.md) |
| Plugins | [Plugins](features/plugins.md) · [Model Intelligence](features/model-intelligence.md) |
| Import | [Import](features/import.md) |

## Other documents

| Document | What it is for |
| --- | --- |
| [Desktop guide](DESKTOP_GUIDE.md) | Install, build and first steps on each system |
| [Windows package](WINDOWS_PORTABLE.md) · [All packages](DESKTOP_PACKAGES.md) | What is in a download, and its checksum |
| [Android pairing guide](ANDROID_HUB.md) | Connecting the Android app step by step |
| [How the app is built](ARCHITECTURE.md) | Parts, data flow and source folders |
| [Tool coverage](PROVIDER_COVERAGE.md) | What is read from each of the 46 tools |
| [Benchmarks and replays](../benchmarks/README.md) | Measuring the app with generated usage |
| [Parity checklist](PARITY_CHECKLIST.md) · [Differences](DESKTOP_PARITY.md) · [Roadmap](ROADMAP.md) | How far the rewrite is |

Most pages in this folder that start with `WINDOWS_` hold test results, measurements and comparisons with the original. Each feature page links to its own under **More**.
