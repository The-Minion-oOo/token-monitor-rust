# Desktop parity with Token Monitor

I use Javis’s v0.108.0 as the reference for the Rust desktop rewrite. The releases up to v0.117.0 have [their own list](PARITY_CHECKLIST.md#javis-v01090-to-v01170). The links below lead to the tested workflows and their remaining checks. The [project checklist](PARITY_CHECKLIST.md) tracks each development step and the separate Windows visual pass. [Reference release](https://github.com/Javis603/token-monitor/releases/tag/v0.108.0)

## Verified workflows

| Area | What I checked |
| --- | --- |
| Windows usage and history | Local collection, date ranges, usage and costs by model, projects, activity, session search, and per-turn details. [History](WINDOWS_HISTORY.md) · [Dashboard](WINDOWS_DASHBOARD.md) · [Session details](WINDOWS_SESSION_DETAILS.md) |
| Windows settings and surfaces | Source selection, pricing and aliases, currency, manual and scheduled exports, tray, shortcuts, Edge Dock, floating bubble, and desktop acceptance. [Collection](WINDOWS_COLLECTION.md) · [Exports](WINDOWS_MANUAL_EXPORTS.md) · [Scheduled exports](WINDOWS_SCHEDULED_EXPORTS.md) · [Desktop acceptance](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_DESKTOP_ACCEPTANCE.md) |
| Quotas and provider coverage | One **Limits** page shows every provider that is turned on, including Codex and Claude Code. The Windows fixture matrix covers the 44 usage rows, 34 quota rows, and 10 session-detail rows of the reference. Raven, Augment Code, the Gemini app and Hermes limits came with later releases. Each row links the evidence and any missing host or sign-in path. [Codex](WINDOWS_CODEX_LIMITS.md) · [Claude Code](WINDOWS_CLAUDE_LIMITS.md) · [Provider coverage](PROVIDER_COVERAGE.md) |
| Yearly recap | Every scene and the card, side by side with Javis v0.114.0 on the same generated year. [Recap](WINDOWS_RECAP.md) · [Comparison](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#yearly-recap) |
| Hub and Android | Desktop Hub connections, shared history and sessions, usage and limits of every device, one list of subscriptions, a Hub build check, standalone collection, Node and Cloudflare Worker compatibility, and Android emulator pairing and reconnect. [Hub client](WINDOWS_DESKTOP_HUB_CLIENT.md) · [Limits of every device](WINDOWS_HUB_DEVICES.md#limits-of-every-device) · [Subscriptions](WINDOWS_SUBSCRIPTIONS.md#one-list-on-every-device) · [Hub interoperability](WINDOWS_HUB_UPLOADS.md) · [Android](ANDROID_HUB.md) · [PR #573](https://github.com/The-Minion-oOo/token-monitor-rust/pull/573) · [PR #608](https://github.com/The-Minion-oOo/token-monitor-rust/pull/608) |
| macOS | Hosted Apple silicon and Intel builds opened Home, Dashboard, menu bar, Settings, and overlay controls. The acceptance issue tracks physical use. [macOS checks](PARITY_CHECKLIST.md#14-macos-desktop) |
| Linux | The x64 AppImage ran in hosted X11 and Wayland desktops. The replays checked usage, tray behavior, Settings, keyring, and launch entry changes. [Linux checks](PARITY_CHECKLIST.md#15-linux-desktop) |
| Integrations and plugins | Provider status ran on three desktops. Quota alerts mounts native settings and sends quota alerts of every provider as notifications in the Windows app. Model Intelligence adds its page to the Windows Dashboard, and I compared it with Javis on screen. OpenAI API Credits adds the balance of an OpenAI account to the limits in the Windows app. All three are built in with a switch that is off at first. Community plugins can't be added. [Integrations](PARITY_CHECKLIST.md#16-platform-and-opt-in-integrations) · [Plugin compatibility](PLUGIN_COMPATIBILITY.md) |
| Migration | Replayed shared workspace language selection and imported language, display size, and archived daily tokens into separate profiles. The rollback replay preserved Windows archived history and restored preferences on both Mac builds and Linux X11. [Localization PR #207](https://github.com/The-Minion-oOo/token-monitor-rust/pull/207) · [Import PR #209](https://github.com/The-Minion-oOo/token-monitor-rust/pull/209) · [Rollback PR #213](https://github.com/The-Minion-oOo/token-monitor-rust/pull/213) |

## The app on macOS and Linux

macOS and Linux have the app of Windows now: the same window, pages, setup, tray, Edge Dock, floating bubble and settings, from the same code. The smaller apps that came before are gone, and their profiles are taken over. I tested both with generated data on hosted computers. A Mac and a Linux computer on a desk still have to follow.

These parts differ from Javis v0.117.0 on a Mac:

- The Notch Panel shows running and waiting Codex sessions and today’s tokens. Javis’s panel has pages, limits, gestures and more settings.
- The window background is the frosted glass of macOS or transparent. Liquid Glass of macOS 26 is missing.
- iCloud Drive shares totals and subscriptions through a folder that I choose. Javis also shares limits, history and devices there, as a sync method of its own.

And on Linux:

- The Edge Dock is an extra. Javis has none there. It needs X11, like the floating bubble and the global shortcut.

### Collection

Every tool counts on the three systems. It watches the files of the tools and reads them again when something changes, on a new day and after Refresh. This Month and All Time follow Today between their own scans. A scan that keeps failing is repeated less often each time. These are the parts:

- [x] One place for what reading usage needs from the system: child processes that end with the app, the identity of files, the folders of the user, and the processes that run.
- [x] The databases, folders and transcripts of every tool, and a watch on them.
- [x] The collector with its history, projects, sessions, Hub client, live rate and Recap.
- [x] Usage from this collector on both systems, with existing profiles kept.
- [ ] Totals of each tool checked on a Mac and on Linux.

Windows and macOS come with SQLite. The Linux app brings its own copy, so it reads the databases of the tools the same way on every distribution, and the AppImage needs nothing from the system for it. The folders of the tools follow Javis v0.114.0 on each system: Application Support on macOS, and the XDG folders on Linux. CatPaw and the Kimi app have no Linux version.

### Limits

- [x] Every check, its schedule, the saved history and the accounts, from the same code as on Windows.
- [x] Saved keys and credentials that only the user can open.
- [x] The Limits page, Home and the settings.
- [ ] A check of each provider with a real account on a Mac and on Linux.

A saved credential is encrypted with a key that only the keyring of the system has: the Keychain on macOS and the Secret Service on Linux. Without a keyring, or while it is locked, the app says so and saves nothing. An existing key is never replaced, also when the app and the agent start for the first time at the same moment. If I say no to the prompt of the Keychain, for example after an update of an unsigned app, the saved accounts and their last readings stay, the provider says that the keyring is locked, and the app asks again only after **Refresh** or when I save an account. The windows never wait for the keyring: accounts are listed without their names until it answers, and an account I save or remove then says that it is waiting. Requests follow the same rules as on Windows for hosts, redirects, size, time and the chosen proxy. The macOS and Linux apps look for the CLIs of the providers on the path and in the folders that their installers use, because an app that wasn’t started from a terminal has a short path.

## First setup

The setup follows Javis v0.114.0: the same four steps, choices, wording and first values. These parts differ:

- The language and the look change while I choose them. The tray icon and the Edge Dock wait for the last step.
- Replay setup only changes what I pick in it. Colors that I set myself stay.
- The accents have tooltips and translated names for screen readers.
- If a choice can't be saved, the window stays open and says so.

My tests check that every step fits the window in every language, that a finished or skipped setup stays away, and that an earlier profile never opens it. I also compared every step with Javis v0.114.0 on screen. [First setup side by side](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#first-setup) On macOS it offers the frosted glass and a transparent window, and on Linux a transparent and a solid one.

## In the terminal

`token-monitor-agent` does what the `tm` command of Javis v0.114.0 does: the setup for an agent, a Hub or both, and a dashboard with the same views, keys, colors and layout. These parts differ:

- It is the agent that was already there, so there is no second program to install. Its options work as before.
- Setup, `status` and the dashboard are in the seven languages of the app, and wide characters keep the columns straight.
- `status` takes the place of `doctor`. To change a choice, I run `setup` again.
- Setup can also ask for numbers line by line, for a screen reader.
- The colors get darker on a light background.
- It downloads no price lists. It uses the ones that the desktop app has saved.
- The secret is encrypted on Windows, and a Hub listens on one address that I choose instead of all of them.
- Limits are off until I turn them on in setup, where Javis has them on. The agent uses only the sign-ins and keys that are already on the computer.
- It has no reasoning effort and no context left, because the agent doesn’t collect them. It doesn’t update itself.
- It counts a computer once. If the app or another agent already sends the usage of this computer to the same Hub, it says so and doesn’t start. With both roles, the Hub starts and the agent waits for its turn.

My tests draw every size from 12 to 200 columns in every language into a buffer. On Windows I also ran it in a pseudo console with generated logs. I haven’t looked at it in Windows Terminal, the old console, or a terminal on Linux or macOS yet. [How to use it](HEADLESS_AGENT.md) · [Side by side](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#terminal-dashboard-and-setup)

## Notch and iCloud on macOS

The Notch panel follows Codex sessions in the last two day folders and searches the older folders every 30 seconds, so a session resumed from an earlier day appears within that time.

A Mac counts in the iCloud totals while its file is in the shared folder. After the file is deleted, the Mac stops counting once its last update is 10 minutes old. A Mac I no longer use keeps its last all-time total in the sum until its file is deleted, as in Javis. If I moved its profile to a new Mac, for example with Migration Assistant, the new Mac leaves out the old file, because that history came along. The old Mac counts again as soon as it writes something newer. This applies on the new Mac only, so a third Mac still adds both files until the old one is deleted.

If I copy a profile to another Mac, the copy gets a new device ID, so the two don't replace each other's file. To notice that, the profile keeps a hash of the Mac's hardware ID and the random device ID. The hardware ID itself is never saved or shared. The usage that came with the copied profile then counts on both Macs, until I delete the old file or the copied logs.

Each Mac writes its file at most once a minute. When another Mac's file is only online, the app asks iCloud Drive to download it and shows the last received totals until then. Totals from more than five minutes in the future don't count. Settings then says that a clock is wrong.

### Subscriptions in iCloud Drive

Macs that use the same folder share one list of subscriptions, in the document format of Javis v0.113.0 (`schemaVersion` 2). Each Mac writes only its own file, and the newest document counts. My files stay in my own folder, so the two apps don't read each other's list there.

- Nothing is shared before **Sync subscriptions between Macs** is on. It is separate from the usage, and every Mac asks for itself.
- The first Mac with subscriptions starts the list. A Mac that joins later gets the shared one.
- A record that only exists on one Mac is never dropped. That Mac asks whether to add or discard it. It also asks when two Macs changed the list at the same moment, or when a record is deleted before the other Mac shared a change of its own.
- While a file isn't downloaded yet or can't be read, nothing is written. The newest list among the other files is still shown.

The **Subscriptions** page shows and changes the shared list, as it does with the list of a Hub. While a Hub is connected, its list counts instead. My tests let two profiles change one list through a folder. It still needs a run on two Macs.

## Codex account switching

I replayed Javis’s system-wide switch with generated auth files. It changed the live workspace, preserved the selected saved file on the first switch, switched back, rejected an overlapping request, and restored the live file after a failed settings write. In Rust, the confirmed selection changes the profile used for quota checks and history, and leaves both auth files unchanged. A switch of its own changes the account that Codex uses. The replay switches there and back, checks that a renewed sign-in is kept, and leaves a password store alone. [Javis replay](../benchmarks/codex_system_switch_reference.cjs) · [Rust replay](../benchmarks/windows_codex_switching.py) · [Windows Codex profiles](WINDOWS_CODEX_PROFILES.md)

## WidgetKit package replay

The Intel and Apple silicon package replays render the small, medium, and large SwiftUI previews from the same generated usage. They check image dimensions, content, retained usage, and clearing the shared snapshot when widgets are disabled. Intel uses Quartz offscreen rendering. The signed WidgetKit gallery and live refresh remain open. [Results](https://github.com/The-Minion-oOo/token-monitor-rust/pull/301) · [Layout fixture](../benchmarks/macos_widget_fixture.swift)

## Still open

| Check | What still needs testing |
| --- | --- |
| 11.11 and 11.13–11.15 | Real provider accounts, remaining sign-in methods, WSL layouts and databases, and other host paths. [Tool quotas #104](https://github.com/The-Minion-oOo/token-monitor-rust/issues/104) · [Web quotas #108](https://github.com/The-Minion-oOo/token-monitor-rust/issues/108) · [WSL #110](https://github.com/The-Minion-oOo/token-monitor-rust/issues/110) · [Provider acceptance #112](https://github.com/The-Minion-oOo/token-monitor-rust/issues/112) |
| 12.7 | Matching and ordering for the remaining shared quota cards. [Shared settings #126](https://github.com/The-Minion-oOo/token-monitor-rust/issues/126) |
| Newer releases | Cursor sync, ChatGPT and Codex cloud tasks with real accounts, pairing through a real HTTPS proxy, the Edge Dock on several displays, windows at 125% to 175%, and matched captures. [List by release](PARITY_CHECKLIST.md#javis-v01090-to-v01170) |
| 13.6 | Pair and reconnect on a physical Android phone over a private route, and see the limits and subscriptions there. [Physical phone #165](https://github.com/The-Minion-oOo/token-monitor-rust/issues/165) |
| 14.6 and 15.5 | Physical Mac VoiceOver, keyboard and pointer, sign-in, displays and fullscreen. Physical Linux FUSE launch and sign-in. [macOS #176](https://github.com/The-Minion-oOo/token-monitor-rust/issues/176) · [Linux #186](https://github.com/The-Minion-oOo/token-monitor-rust/issues/186) |
| 16.1, 16.2 and 16.4 | WidgetKit gallery and live refresh on a signed install, actual iCloud delivery, and activity in a signed-in Discord client. [WidgetKit #188](https://github.com/The-Minion-oOo/token-monitor-rust/issues/188) · [iCloud #190](https://github.com/The-Minion-oOo/token-monitor-rust/issues/190) · [Discord #194](https://github.com/The-Minion-oOo/token-monitor-rust/issues/194) |
| 18.3 | Verify publisher-signed packages and macOS notarization. [Package signing #210](https://github.com/The-Minion-oOo/token-monitor-rust/issues/210) |
| V5 and V7–V17 | Compare the remaining Windows screens and overlays using matched inputs and window settings, and check the tray menu and its notification on a real taskbar. [Windows visual checks](PARITY_CHECKLIST.md#windows-visual-parity-open) |

Preview 5 packages and Windows, macOS, and Linux measurements are linked in the release notes. [Preview 5 results](https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag/v0.1.0-preview.5)
