<p align="center">
  <img src="docs/assets/studio/token-monitor-rust.webp" width="100%" alt="Token Monitor Rust. Know what your AI coding uses. Tokens, estimated cost and limits, on your desktop and on your phone.">
</p>

<p align="center">
  <a href="https://github.com/The-Minion-oOo/token-monitor-rust/releases"><img src="docs/assets/studio/desktop.png" width="314" alt="Download the desktop preview for Windows, macOS or Linux"></a>
  <a href="https://github.com/The-Minion-oOo/token-monitor-android/releases/latest"><img src="docs/assets/studio/phone.png" width="285" alt="Get the companion app for Android 8 and up"></a>
</p>

<p align="center">
  <a href="#get-started">Get started</a> ·
  <a href="#supported-tools">Supported tools</a> ·
  <a href="#performance">Performance</a> ·
  <a href="#android">Android</a> ·
  <a href="#one-phone-app-for-all-your-trackers">All your trackers</a> ·
  <a href="#privacy">Privacy</a> ·
  <a href="#documentation">Docs</a>
</p>

**Token Monitor Rust** reads the usage logs on your computer. Check today’s total in the Windows tray, see when a limit resets, or find the session behind a spike in usage.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/readme/desktop-dark.webp">
  <img src="docs/assets/readme/desktop-light.webp" width="100%" alt="Three Windows app screens with sample data. Home shows 3,474,544 tokens, an estimated cost and the Codex limits that are left. Sessions lists individual tasks. Trends compares the last seven days.">
</picture>

<p align="center"><sub>Every picture on this page uses sample data.</sub></p>

- **[Home](docs/WINDOWS_HOME.md)** shows tokens and estimated cost for today, this month or all time. Keep the total in the tray, at the edge of the screen or in a floating bubble.
- **[Sessions](docs/WINDOWS_SESSIONS_VISUAL.md)** lets you search by title and see the usage of a single reply, when the tool records it.
- **[Trends](docs/WINDOWS_DASHBOARD.md)** shows how your usage changes from day to day. When a tool deletes its old logs, the app [keeps the usage it already counted](docs/WINDOWS_HISTORY.md#usage-of-deleted-logs).

> [!NOTE]
> **This is a preview.** Windows has the most features, and macOS and Linux builds are ready to try. This page shows the newest development build. Some of it, such as Live Flow, is **coming soon** to the download. The app keeps its own data, so you can run it next to [Javis’s original Token Monitor](https://github.com/Javis603/token-monitor).

## Supported tools

<img src="docs/assets/studio/tools.webp" width="100%" alt="Seven of the supported tools, shown as keycaps: Codex, Claude Code, Gemini CLI, Copilot, OpenCode, Kiro and Cline.">

The current Windows build tracks usage from **46 coding tools**, including the seven above, Kimi, Qwen, Zed and Goose. [WSL collection](docs/WINDOWS_WSL_USAGE.md) is off by default. The macOS and Linux builds from source use the same list. So far, I’ve checked each tool’s totals only on Windows.

**Usage, limits and reply details vary by tool.** The current build uses the existing Codex and Claude Code sign-ins to check limits. You can set up other providers in Settings.

[Check coverage for your tool →](docs/PROVIDER_COVERAGE.md)

## Get started

Open [desktop releases](https://github.com/The-Minion-oOo/token-monitor-rust/releases) and look for the filename ending that matches your computer.

- **[Windows](docs/WINDOWS_PORTABLE.md):** Extract the entire `windows-x64.zip` archive and run `token-monitor-rust.exe`.
- **[Mac](docs/DESKTOP_GUIDE.md#build-the-macos-app):** Choose `macos-arm64.zip` for Apple silicon or `macos-x86_64.zip` for Intel. Move the app to Applications and open it.
- **[Linux](docs/DESKTOP_GUIDE.md#build-the-linux-app):** Make `linux-x86_64.AppImage` executable and run it.

The app finds your local logs and shows today’s total. You don’t need a Token Monitor account. You can [pair a phone](#android) later.

The preview packages are unsigned. Windows or macOS may warn you on first launch. Each download has a matching SHA-256 file. [Package details and checksums](docs/DESKTOP_PACKAGES.md)

## Where did your tokens go?

**Live Flow** follows your usage from your computer to each workspace and session. In this example, *mobile-companion* used 1.6 million of the day’s 3.5 million tokens, and *Draft the release notes* was the largest session still running.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/studio/live-flow-dark.webp">
  <img src="docs/assets/studio/live-flow-light.webp" width="100%" alt="The Windows Dashboard with sample data. Live Flow links My PC, with 3.5M tokens, to three workspaces: mobile-companion with 1.6M, research-workspace with 1.5M and automation-lab with 393.5K. Each workspace links to its sessions.">
</picture>

<p align="center"><sub><b>Coming soon.</b> Live Flow is in the development build and will be in the next download.</sub></p>

Open **Dashboard → Live Flow** and point to a workspace to highlight its sessions. When a tool doesn’t provide session details, the Dashboard groups usage by tool and model instead.

## Performance

I ran Token Monitor v0.109.0 and the December 24, 2026 Rust development build on the **same Windows PC with 3,160 sample sessions**. Rust used less memory and reopened sooner. It spent more CPU time in the first minute reading the full history.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/studio/windows-dark.webp">
  <img src="docs/assets/studio/windows-light.webp" width="100%" alt="Rust versus the original on Windows. Memory while open was 152 versus 572 MiB. Reopening took 0.2 versus 2.1 seconds. CPU time in the first minute was 4.7 versus 1.0 seconds.">
</picture>

<p align="center"><sub>Lower is better. Each pair of bars has its own scale. These measurements apply to the builds tested.</sub></p>

<details open>
<summary><b>All Windows measurements and test conditions</b></summary>

| Measurement | Original v0.109.0 | Rust development build |
| --- | ---: | ---: |
| Memory with window open | 572 MiB | **152 MiB** |
| Memory with window hidden | 626 MiB | **154 MiB** |
| Reopen to today’s total | 2.1 s | **0.2 s** |
| First launch to today’s total | 5.1 s | **3.4 s** |
| New reply to updated total | 2.9 s | **2.2 s** |
| CPU time per minute with window hidden | 0.77 s | **0.03 s** |
| CPU time in the first minute | **1.0 s** | 4.7 s |

I measured each kind of launch three times and used the median. The update test covered two replies. Each memory and CPU measurement covered one minute, with Home open in Rust and Dashboard open in the original for the visible-window test.

Raw measurements for [Token Monitor](benchmarks/windows_december_2026_javis.json) and [Rust](benchmarks/windows_december_2026_rust.json).

</details>

<details open>
<summary><b>Live Flow on Windows</b></summary>

| With Live Flow open | Original v0.109.0 | Rust development build |
| --- | ---: | ---: |
| CPU as a share of one core | 36.5% | **3.5%** |
| Memory | 365–389 MiB | **106–114 MiB** |

Both windows were the same size, with identical sample usage, three active sessions and motion on. I set the original to keep drawing on the test desktop. The CPU numbers are medians of 60-second runs, four for Rust and three for the original. This was a separate test, and the code has changed since then.

</details>

<details open>
<summary><b>macOS and Linux results</b></summary>

The [current download](https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag/v0.1.0-preview.5) opened sooner and used less memory than the original on both systems. Its one-minute polling interval made live updates slower. The development build watches files for changes. I haven’t measured that version yet.

</details>

## Android

Leave a coding task running and check its progress from your phone. [Token Monitor for Android](https://github.com/The-Minion-oOo/token-monitor-android) shows totals, models, trends and available limits over home Wi-Fi or Tailscale. Widgets put those numbers on your home screen.

<img src="docs/assets/studio/android.webp" width="100%" alt="Android Home, Trends and two home-screen widgets showing sample totals and remaining limits from the original Token Monitor.">

<p align="center"><sub>Sample screens from the original Token Monitor. Rust pairing passed in an emulator. <a href="https://github.com/The-Minion-oOo/token-monitor-rust/issues/165">Physical-phone verification</a>, including limits, is pending.</sub></p>

The free companion is read-only and supports twelve languages on Android 8 and up. It has no ads or analytics.

### Pair with Windows

1. Open **Settings → Multi-device Sync**. In the development build, set **Sync method** to **Host hub on this device**.
2. Choose your Tailscale or trusted home network address and select **Save**. In today’s download, choose the address and select **Start sharing**.
3. On Android, open **Settings → Connection → Add Hub**. Enter the address and secret shown on the PC.

[Get the APK](https://github.com/The-Minion-oOo/token-monitor-android/releases/latest) · [Pairing guide](docs/ANDROID_HUB.md#pair-from-windows-settings) · [More Android screens](https://github.com/The-Minion-oOo/token-monitor-android#readme)

## One phone app for all your trackers

People track AI usage with different tools. I’m growing the Android app so one app on your phone can handle them all, and you can switch between them.

| Usage tracker | On Android |
| --- | --- |
| [Token Monitor](https://github.com/Javis603/token-monitor) by Javis | Ready |
| Token Monitor Rust | Ready to try, with totals, costs, models, trends and limits. The [check on a real phone](https://github.com/The-Minion-oOo/token-monitor-rust/issues/165) is still open. |
| [Tokscale](https://github.com/junhoyeo/tokscale) by Junho Yeo | **Coming.** I’m testing it on my phone now. [Follow the discussion](https://github.com/junhoyeo/tokscale/issues/1846) |
| More trackers | Planned. [Tell me which one you use](https://github.com/The-Minion-oOo/token-monitor-android/issues/new) |

The Android app is my own project and isn’t an official app of these trackers.

## Privacy

**Phone sharing is off by default.** If you enable it, the Hub shares totals, costs, model names, plans and limits. Your raw logs, prompts and source code stay on your computer.

- **Optional sharing.** Session titles, session usage, session details and project names have separate controls. You can also hide titles in the Windows app. The Hub asks before sharing your subscriptions.
- **Accounts.** A Hub can forward account emails received from the original desktop app. Limit checks use your saved key or sign-in with the corresponding provider.

[What the Hub shares](docs/ANDROID_HUB.md) · [How it combines devices](docs/WINDOWS_HUB_DEVICES.md#limits-of-every-device)

## Documentation

I’m rebuilding the original features one at a time. The [parity checklist](docs/PARITY_CHECKLIST.md) tracks progress. If something looks wrong, [open an issue](https://github.com/The-Minion-oOo/token-monitor-rust/issues).

| Desktop | Development | Other setups |
| --- | --- | --- |
| [Desktop guide](docs/DESKTOP_GUIDE.md) | [Desktop parity](docs/DESKTOP_PARITY.md) | [Standalone Hub](docs/STANDALONE_HUB.md) |
| [Windows Home](docs/WINDOWS_HOME.md) | [Tool coverage](docs/PROVIDER_COVERAGE.md) | [Headless agent](docs/HEADLESS_AGENT.md) |
| [Dashboard](docs/WINDOWS_DASHBOARD.md) | [Roadmap](docs/ROADMAP.md) | [WSL usage](docs/WINDOWS_WSL_USAGE.md) |

## Thank you, Javis

This project exists because of [**Token Monitor by Javis**](https://github.com/Javis603/token-monitor). I love it and use it every day. Its design, features and Hub guide this rebuild, and it’s still the most complete desktop experience. If you find it useful, please give Javis a star.

I started the Rust version to see how light the same app could be, and the Android app so I could check my usage away from my desk. I maintain both on my own.

Thanks also to [Tokscale](https://github.com/junhoyeo/tokscale) by Junho Yeo. The app reads usage logs with [Javis’s build of its scanner](https://github.com/Javis603/tokscale).

## License

Copyright © 2026 The-Minion-oOo

Token Monitor Rust is licensed under the [GNU Affero General Public License, version 3 only](LICENSE). Code reused from Token Monitor retains [its MIT license](scripts/packaging/licenses/token-monitor-MIT.txt). Fonts, icons and libraries retain their own licenses. Each desktop package includes `THIRD-PARTY-NOTICES.txt`.

[Third-party notices](scripts/packaging/licenses) · [README artwork credits](docs/assets/studio/CREDITS.md) · [Back to top ↑](#readme)
