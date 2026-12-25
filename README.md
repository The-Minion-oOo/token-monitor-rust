<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/readme/banner-dark.webp">
    <img src="docs/assets/readme/banner-light.webp" alt="Token Monitor Rust. Know what your AI coding uses. The Windows app shows token totals, limits, models and activity, and the Android companion shows the same totals. All of it is made-up data." width="100%">
  </picture>
</p>

<h1 align="center">Token Monitor Rust</h1>

<p align="center">
  <b>See what your AI coding tools use, what it costs and how much is left.</b><br>
  A small native app for your desktop, with the same totals on your phone.
</p>

<p align="center">
  <a href="https://github.com/The-Minion-oOo/token-monitor-rust/releases"><img src="docs/assets/readme/download-desktop.png" alt="Download for desktop: Windows, macOS and Linux" width="300"></a>
  <a href="https://github.com/The-Minion-oOo/token-monitor-android/releases/latest"><img src="docs/assets/readme/download-android.png" alt="Get the Android app: Android 8 or newer" width="300"></a>
</p>

<p align="center">
  <a href="#why-try-it">Why try it</a> ·
  <a href="#small-and-quick">Speed and memory</a> ·
  <a href="#on-your-phone">Android app</a> ·
  <a href="#one-phone-app-for-all-your-trackers">Coming next</a> ·
  <a href="#get-started">Get started</a> ·
  <a href="#thank-you-javis">Credits</a>
</p>

> [!NOTE]
> This is a preview. Windows is the furthest along, and macOS and Linux builds are ready to try. It keeps its own data, so you can run it next to the original Token Monitor.

## Why try it

<table>
  <tr>
    <td valign="top" width="33%"><b>Know today’s total</b><br>Tokens and estimated cost for today, this month and all time, by tool and by model.</td>
    <td valign="top" width="33%"><b>See limits before you hit them</b><br>See what’s left and when it resets. Codex uses its own sign-in and Claude Code its status line. You can add other providers in Settings.</td>
    <td valign="top" width="33%"><b>Find what used the most</b><br>Search your sessions, then open one to see the tokens behind each reply.</td>
  </tr>
  <tr>
    <td valign="top" width="33%"><b>Glance, don’t dig</b><br>Keep usage in the Windows tray, on the edge of the screen or in a floating bubble.</td>
    <td valign="top" width="33%"><b>Keep your history</b><br>Daily totals are saved on your computer for up to 400 days, so your trends can outlast a tool’s old logs.</td>
    <td valign="top" width="33%"><b>Private by default</b><br>Your logs are read on your computer. Phone sharing is off until you turn it on, and it sends totals, model names, plans and limits, not prompts or code. A Hub shares my subscriptions only after I agree, and it passes on account emails if the original desktop app sends them. Session titles are shared only if you turn that on, and on Windows you can hide them in the app too. Limit checks send a saved key or sign-in to its own provider.</td>
  </tr>
</table>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/readme/desktop-dark.webp">
  <img src="docs/assets/readme/desktop-light.webp" alt="Three Windows app screens with made-up data: Home with today’s total, limits and activity, Sessions with tokens per session, and Trends with the last 7 days of usage." width="100%">
</picture>

<p align="center"><sub>Every picture on this page uses made-up data. The desktop pictures show the current development build, which is newer than Preview 5.</sub></p>

**Works with 46 AI coding tools on Windows,** including Codex, Claude Code, Gemini CLI, GitHub Copilot, OpenCode, Cline, Kiro, Kimi, Qwen, Zed and Goose. The macOS and Linux builds from source count the same tools, but I’ve checked the totals of each tool only on Windows. On Windows you can also count tools that run inside WSL. That setting starts off. [Every tool and what I tested](docs/PROVIDER_COVERAGE.md)

## Small and quick

I ran the original Token Monitor v0.109.0 and a Rust build from December 24, 2026 on the same Windows PC, with the same 3,160 made-up sessions.

| Windows | Token Monitor v0.109.0 | Rust development build |
| --- | ---: | ---: |
| Memory with the window open | 572 MiB | **152 MiB** |
| Memory with the window hidden | 626 MiB | **154 MiB** |
| Reopening the app to today’s total | 2.1 s | **0.2 s** |
| First launch to today’s total | 5.1 s | **3.4 s** |
| New reply to updated total | 2.9 s | **2.2 s** |
| CPU time per minute with the window hidden | 0.77 s | **0.03 s** |
| CPU time in the first minute after launch | **1.0 s** | 4.7 s |

These are small samples: the median of three launches of each kind, two new replies, and one minute for each memory and CPU value. The open window was Home in Rust and the Dashboard in the original. Rust works harder right after a first launch, because it reads your whole history then. Raw results: [original](benchmarks/windows_december_2026_javis.json) · [Rust](benchmarks/windows_december_2026_rust.json)

On macOS and Linux, I compared Desktop Preview 5. It also opened sooner and used less memory, but it checked for new usage once a minute, so live updates took longer than the original’s. The current code watches the files instead. I haven’t measured it yet. [Results for all three systems](https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag/v0.1.0-preview.5)

I also compared the Dashboard’s Live Flow view with v0.109.0. I used a development build from after Preview 5, and the app has changed since, so the next preview may differ.

| Windows, Live Flow open | Token Monitor v0.109.0 | Rust development build |
| --- | ---: | ---: |
| CPU, share of one core | 36.5% | **3.5%** |
| Memory | 365–389 MiB | **106–114 MiB** |

Both apps had the same made-up usage, the same window size, three running sessions and motion on. CPU is the median of 60-second runs, four for Rust and three for the original, which was set to keep drawing on the test desktop.

## On your phone

<a href="https://github.com/The-Minion-oOo/token-monitor-android">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/readme/android-dark.webp">
    <img src="docs/assets/readme/android-light.webp" alt="Token Monitor for Android with made-up data: the Home, Limits and Trends screens and the home-screen widget. The pictures come from the original Token Monitor." width="100%">
  </picture>
</a>

<p align="center"><sub>These pictures come from the original Token Monitor. The Rust version sends limits now too, but I haven’t checked them on a phone yet.</sub></p>

[**Token Monitor for Android**](https://github.com/The-Minion-oOo/token-monitor-android) is my free companion app. Leave a long task running, walk away, and check on it from your phone.

- **Live totals and trends** from your own computer, over home Wi-Fi or Tailscale.
- **Limits** of the providers you turned on, with what’s left and when it resets.
- **Home-screen widgets** for usage, models, activity and limits.
- **Read-only.** The phone can’t change anything on your computer. There are no ads or analytics.
- **Twelve languages,** on Android 8 or newer.

It works with the original Token Monitor and with this Rust version. [Get the APK](https://github.com/The-Minion-oOo/token-monitor-android/releases/latest) · [See more screens](https://github.com/The-Minion-oOo/token-monitor-android#readme)

## One phone app for all your trackers

People track AI usage with different tools. I’m growing the Android app so one app on your phone can handle them all, and you can switch between them.

| Usage tracker | On Android |
| --- | --- |
| [Token Monitor](https://github.com/Javis603/token-monitor) by Javis | Ready |
| Token Monitor Rust | Ready to try. It shares totals, costs, models, trends and limits. Pairing passed in an emulator, and the [check on a real phone](https://github.com/The-Minion-oOo/token-monitor-rust/issues/165) is still open |
| [Tokscale](https://github.com/junhoyeo/tokscale) by Junho Yeo | **Coming.** I’m testing it on my phone now. [Follow the discussion](https://github.com/junhoyeo/tokscale/issues/1846) |
| More trackers | Planned. [Tell me which one you use](https://github.com/The-Minion-oOo/token-monitor-android/issues/new) |

The Android app is my own project and isn’t an official app of these trackers.

## Get started

1. **Download** the newest preview from [Releases](https://github.com/The-Minion-oOo/token-monitor-rust/releases).

   | Your computer | File to get | Then |
   | --- | --- | --- |
   | Windows | `windows-x64.zip` | Extract the whole ZIP and open `token-monitor-rust.exe`. [Windows setup](docs/WINDOWS_PORTABLE.md) |
   | Mac | `macos-arm64.zip` for Apple silicon, `macos-x86_64.zip` for Intel | Move the app to Applications and open it. [Mac guide](docs/DESKTOP_GUIDE.md#build-the-macos-app) |
   | Linux | `linux-x86_64.AppImage` | Make it executable and open it. [Linux guide](docs/DESKTOP_GUIDE.md#build-the-linux-app) |

2. **Open it.** There’s no account to create. It finds your usage logs and shows today’s total.
3. **Add your phone (optional).** On Windows, open **Settings → Multi-device Sync** and set **Sync method** to **Host hub on this device**. Pick your Tailscale or home network address and choose **Save**. In Preview 5, choose **Start sharing** instead. Then enter the address and secret in the Android app. [Pairing steps](docs/ANDROID_HUB.md#pair-from-windows-settings)

The previews aren’t signed by a verified publisher yet, so Windows or macOS may warn you the first time. Each download has a SHA-256 file to check it against. [Package details](docs/DESKTOP_PACKAGES.md)

## Where it stands

I’m rebuilding the original’s features one at a time and checking each one against it. The [parity checklist](docs/PARITY_CHECKLIST.md) shows what works and what’s left. If something looks wrong, [open an issue](https://github.com/The-Minion-oOo/token-monitor-rust/issues) and I’ll look into it.

| Use it | Look deeper | Run it elsewhere |
| --- | --- | --- |
| [Desktop guide](docs/DESKTOP_GUIDE.md) | [Desktop parity](docs/DESKTOP_PARITY.md) | [Standalone Hub](docs/STANDALONE_HUB.md) |
| [Windows Home](docs/WINDOWS_HOME.md) | [Tool coverage](docs/PROVIDER_COVERAGE.md) | [Headless agent](docs/HEADLESS_AGENT.md) |
| [Dashboard](docs/WINDOWS_DASHBOARD.md) | [Roadmap](docs/ROADMAP.md) | [WSL usage](docs/WINDOWS_WSL_USAGE.md) |

## Thank you, Javis

This project exists because of [**Token Monitor by Javis**](https://github.com/Javis603/token-monitor). I love it and use it every day. Its design, features and Hub are what I’m following here, and it’s the more complete app today. If you want the full experience on your desktop, start there and give it a star.

I started the Rust version to see how light the same app could be, and the Android app so I could check my usage away from my desk. I maintain both on my own.

Thanks also to [Tokscale](https://github.com/junhoyeo/tokscale) by Junho Yeo. Its scanner reads the usage logs, through [Javis’s build](https://github.com/Javis603/tokscale).

## License

Copyright © 2026 The-Minion-oOo

Token Monitor Rust is licensed under the [GNU Affero General Public License, version 3 only](LICENSE). Parts I reused from Token Monitor stay under [its MIT license](scripts/packaging/licenses/token-monitor-MIT.txt). Fonts, icons and libraries keep their own licenses. Each desktop download lists them in `THIRD-PARTY-NOTICES.txt`. [Third-party notices in this repository](scripts/packaging/licenses)
