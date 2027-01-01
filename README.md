<p align="center">
  <img src="docs/assets/studio/token-monitor-rust.webp" width="100%" alt="Token Monitor Rust. Know what your AI coding uses. Tokens, estimated cost and limits, on your desktop and on your phone.">
</p>

<p align="center">
  <a href="https://github.com/The-Minion-oOo/token-monitor-rust/releases"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/story/desktop-dark.webp"><img src="docs/assets/story/desktop-light.webp" width="300" alt="Download the desktop preview for Windows, macOS or Linux"></picture></a>
  <a href="https://github.com/The-Minion-oOo/token-monitor-android/releases/latest"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/story/get-android-dark.webp"><img src="docs/assets/story/get-android-light.webp" width="300" alt="Get the companion app for Android 8 and up"></picture></a>
</p>

<p align="center">
  <a href="#get-started">Get started</a> · <a href="#performance">Performance</a> · <a href="#android">Android</a> · <a href="#privacy">Privacy</a> · <a href="#documentation">Docs</a>
</p>

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/story/dashboard-dark.webp"><img src="docs/assets/story/dashboard-light.webp" width="100%" alt="The Dashboard shows 3,474,544 tokens and $1.67 today, and follows them from the PC to three projects and their sessions."></picture>

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/story/tools-dark.webp"><img src="docs/assets/story/tools-light.webp" width="100%" alt="Claude Code, Codex, Gemini CLI, Cursor, Copilot, OpenCode, Cline and 39 more AI coding tools in one place."></picture>

<p align="center"><sub>The current Windows build covers 46 coding tools, and the details vary by tool. <a href="docs/PROVIDER_COVERAGE.md">Find yours</a></sub></p>

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/story/today-dark.webp"><img src="docs/assets/story/today-light.webp" width="100%" alt="Two views of the desktop app. Home shows what is left of each limit and what is running. Sessions lists every session with its tokens and cost."></picture>

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/story/year-dark.webp"><img src="docs/assets/story/year-light.webp" width="100%" alt="A 3D view of a whole year of token use, with one column for each day."></picture>

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/story/trends-dark.webp"><img src="docs/assets/story/trends-light.webp" width="100%" alt="A 30-day chart that compares Codex and Claude day by day."></picture>

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/story/habits-dark.webp"><img src="docs/assets/story/habits-light.webp" width="100%" alt="An activity grid with a usage trend, and a list of models with their tokens and cost."></picture>

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/story/edge-dark.webp"><img src="docs/assets/story/edge-light.webp" width="100%" alt="The Edge Dock at the side of the screen, with a card that shows the details of one tool."></picture>

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/story/looks-dark.webp"><img src="docs/assets/story/looks-light.webp" width="100%" alt="The same Home view in the Dark, Light and Classic themes."></picture>

<p align="center"><sub>These pictures use sample data and show the Windows app. macOS and Linux have the same pages since Preview 7.</sub></p>

## Performance

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/story/speed-dark.webp"><img src="docs/assets/story/speed-light.webp" width="100%" alt="Rust compared with the original on Windows. Memory in use: 156 and 567 MiB. Time to reopen: 0.2 and 2.0 seconds. CPU in the first minute: 7.1 and 11.2 seconds."></picture>

<p align="center"><sub>Lower is better, and each chart has its own scale. Measured in December 2026 on the same PC with 3,160 sample sessions. The CPU chart compares newer versions of both apps than the other two.</sub></p>

<details open>
<summary><b>All Windows measurements and test conditions</b></summary>

| Measurement | Original v0.114.0 | Rust development build |
| --- | ---: | ---: |
| Memory with window open | 567 MiB | **156 MiB** |
| Memory with window hidden | 569 MiB | **155 MiB** |
| Reopen to today’s total | 2.0 s | **0.2 s** |
| First launch to today’s total | 5.0 s | **4.5 s** |
| New reply to updated total | 2.5 s | **1.8 s** |

I used the December 26 Rust build, measured each kind of launch three times and took the median. The update test covered two replies. Each memory measurement covered one minute, with Home open in Rust and Dashboard open in the original for the visible-window test. Raw measurements for [Token Monitor](benchmarks/windows_december_2026_javis.json) and [Rust](benchmarks/windows_december_2026_rust.json).

| CPU time per minute, scanner included | Original v0.115.0 | Rust development build |
| --- | ---: | ---: |
| First minute after starting the app | 11.2 s | **7.1 s** |
| Window open | **0.17 s** | 0.19 s |
| Window hidden | 0.28 s | **0.02 s** |

These are December 30 builds, with three starts each, a new profile every time and Home open in both apps. Each number is the median. [Raw CPU measurements](benchmarks/windows_december_2026_start_cpu.json)

**An earlier version of this page said 5.8 s for Rust and 0.5 s for the original in the first minute.** I had only started counting once today’s total was on screen, and by then the original had finished most of its work. The new numbers count from the moment each app starts.

</details>

<details open>
<summary><b>Live Flow on Windows</b></summary>

| With Live Flow open | Original v0.114.0 | Rust development build |
| --- | ---: | ---: |
| CPU with the window in front | 25.3% | **3.9%** |
| CPU while another window is active | 26.5% | **0.1%** |
| Memory | 342–343 MiB | **115 MiB** |

The CPU numbers are a share of one processor core, not of the whole PC.

**The apps don’t draw the same amount, and that explains part of the difference.** The original draws on every screen refresh, about 74 times a second on this monitor, and also animates the cards and connection points. Rust draws the lines about 30 times a second while a pulse moves, and pauses them while another window is active. With the still 2D view in place of Live Flow, the original used 5.6% and Rust 2.2%.

Both windows were the same size on a normal screen, with identical sample usage, two active sessions and motion on. Each CPU number is the median of three 45-second runs, counted in processor cycles. Graphics card use was similar in both apps, at 1–3% with the window in front. Memory here counts only what each app doesn’t share with other programs, so it’s lower than in the first table. [Raw Live Flow measurements](benchmarks/windows_december_2026_live_flow.json)

</details>

<details open>
<summary><b>macOS and Linux results</b></summary>

[Preview 5](https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag/v0.1.0-preview.5) opened sooner and used less memory than the original on both systems. Its one-minute polling interval made live updates slower. Later previews watch files for changes. I haven’t measured those on macOS and Linux yet.

</details>

## Android

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/story/android-dark.webp"><img src="docs/assets/story/android-light.webp" width="100%" alt="The Android app shows the total and what is left of each limit. Two home-screen widgets show the same numbers."></picture>

<p align="center"><sub>Sample screens from the original Token Monitor. I tested Rust pairing in an emulator. The <a href="https://github.com/The-Minion-oOo/token-monitor-rust/issues/165">check on a real phone</a> is still open.</sub></p>

The [Android app](https://github.com/The-Minion-oOo/token-monitor-android) is free and read-only, with no ads or analytics. It works over home Wi-Fi or Tailscale.

[Get the APK](https://github.com/The-Minion-oOo/token-monitor-android/releases/latest) · [Pairing guide](docs/ANDROID_HUB.md#pair-from-windows-settings) · [More Android screens](https://github.com/The-Minion-oOo/token-monitor-android#readme)

<details>
<summary><b>Pair with Windows in three steps</b></summary>

1. Open **Settings → Multi-device Sync** and set **Sync method** to **Host hub on this device**.
2. Choose your Tailscale or trusted home network address and select **Save**.
3. On Android, open **Settings → Connection → Add Hub**. Enter the address and secret shown on the PC.

</details>

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/story/trackers-dark.webp"><img src="docs/assets/story/trackers-light.webp" width="100%" alt="Token Monitor by Javis is ready, Token Monitor Rust is ready to try, Tokscale by Junho Yeo is coming and more trackers are planned, all in one Android app."></picture>

| Usage tracker | On Android |
| --- | --- |
| [Token Monitor](https://github.com/Javis603/token-monitor) by Javis | Ready |
| Token Monitor Rust | Ready to try, with totals, costs, models, trends and limits. The [check on a real phone](https://github.com/The-Minion-oOo/token-monitor-rust/issues/165) is still open. |
| [Tokscale](https://github.com/junhoyeo/tokscale) by Junho Yeo | **Coming.** I’m testing it on my phone now. [Follow the discussion](https://github.com/junhoyeo/tokscale/issues/1846) |
| More trackers | Planned. [Tell me which one you use](https://github.com/The-Minion-oOo/token-monitor-android/issues/new) |

The Android app is my own project and isn’t an official app of these trackers.

## Privacy

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/story/privacy-dark.webp"><img src="docs/assets/story/privacy-light.webp" width="100%" alt="Raw logs, prompts, source code, saved keys and sign-ins stay on your PC. Sharing is off until you turn it on. Then totals, costs, tool and model names, plans and limits go through your own Hub to your phone and other computers."></picture>

- **Your own Hub.** It runs on this PC or another computer you choose. Your phone and other computers connect to it with a secret, over home Wi-Fi or Tailscale.
- **Optional sharing.** Session titles, session usage, session details and project names have separate controls. You can also hide titles in the Windows app. The Hub asks before sharing your subscriptions.
- **Accounts.** A Hub can forward account emails received from the original desktop app. Limit checks use your saved key or sign-in with the corresponding provider.

[What the Hub shares](docs/ANDROID_HUB.md) · [How it combines devices](docs/WINDOWS_HUB_DEVICES.md#limits-of-every-device)

## Get started

Pick your file from the [desktop releases](https://github.com/The-Minion-oOo/token-monitor-rust/releases).

- **[Windows](docs/WINDOWS_PORTABLE.md):** Extract the entire `windows-x64.zip` archive and run `token-monitor-rust.exe`.
- **[Mac](docs/DESKTOP_GUIDE.md#build-the-macos-app):** Choose `macos-arm64.zip` for Apple silicon or `macos-x86_64.zip` for Intel. Move the app to Applications and open it.
- **[Linux](docs/DESKTOP_GUIDE.md#build-the-linux-app):** Make `linux-x86_64.AppImage` executable and run it.

You don’t need an account. The preview packages are unsigned, so Windows or macOS may warn you on first launch. [Package details and checksums](docs/DESKTOP_PACKAGES.md)

> [!NOTE]
> **This is a preview.** Since Preview 7 the same app runs on Windows, macOS and Linux. I use it on Windows. On macOS and Linux only hosted computers have tested it so far. It keeps its own data, so you can run it next to [Javis’s original Token Monitor](https://github.com/Javis603/token-monitor).

## Documentation

I’m rebuilding the original features one at a time. The [parity checklist](docs/PARITY_CHECKLIST.md) tracks progress. Every feature with its page is in [All features](docs/README.md). If something looks wrong, [open an issue](https://github.com/The-Minion-oOo/token-monitor-rust/issues).

| Desktop | Development | Other setups |
| --- | --- | --- |
| [Desktop guide](docs/DESKTOP_GUIDE.md) | [How the app is built](docs/ARCHITECTURE.md) | [Standalone Hub](docs/STANDALONE_HUB.md) |
| [Home](docs/features/home.md) | [Tool coverage](docs/PROVIDER_COVERAGE.md) | [Headless agent](docs/HEADLESS_AGENT.md) |
| [Dashboard](docs/features/dashboard.md) | [Roadmap](docs/ROADMAP.md) | [WSL usage](docs/WINDOWS_WSL_USAGE.md) |
| [All features](docs/README.md) | [Desktop parity](docs/DESKTOP_PARITY.md) | |

## Thank you, Javis

This project exists because of [**Token Monitor by Javis**](https://github.com/Javis603/token-monitor). I love it and use it every day. Its design, features and Hub guide this rebuild, and it’s still the most complete desktop experience. If you find it useful, please give Javis a star.

Thanks also to [Tokscale](https://github.com/junhoyeo/tokscale) by Junho Yeo. The app reads usage logs with [Javis’s build of its scanner](https://github.com/Javis603/tokscale).

## License

Copyright © 2026 The-Minion-oOo

Token Monitor Rust is licensed under the [GNU Affero General Public License, version 3 only](LICENSE). Code reused from Token Monitor retains [its MIT license](scripts/packaging/licenses/token-monitor-MIT.txt). Fonts, icons and libraries retain their own licenses. Each desktop package includes `THIRD-PARTY-NOTICES.txt`.

[Third-party notices](scripts/packaging/licenses) · [README artwork credits](docs/assets/studio/CREDITS.md) · [Back to top ↑](#readme)
