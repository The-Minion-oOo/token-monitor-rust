# Codex limits on Windows

Open **Limits** from the page menu. Codex has its own row there beside the other providers. The meters show the percentage left, or the percentage used with **Bars show → Used**, and the time until reset. Hover over a meter for its history. Separate model quotas have their own meter. While the page is open, the app reads the limits again at the interval under **Settings → AI Tool Limits → Refresh**. **Refresh** in the footer checks every provider that is on, and the button beside Codex checks only Codex.

In a new profile the app also reads Codex limits in the background at that interval. An earlier profile reads them only while the page is open, until Codex is turned on in Settings. [Background checks](WINDOWS_TOOL_QUOTAS.md#background-checks)

A percentage stops showing at the window’s reset. Without a newer reading, it also stops one minute after the next timed read was due, and never sooner than five minutes. A timed read keeps the last numbers on screen until it finishes, and a failed read clears them. If Codex omits a reset time, the row follows the same time limit. A fresh reading with no windows has its own message.

The page uses the installed Codex executable and its account limits request. Native `codex.exe` on PATH and the standard Windows npm install are supported. The existing Codex sign-in supplies the account. A Hub gets the readings when this computer hosts it or shares its usage there, without the sign-in or the email address. [What is sent](WINDOWS_HUB_DEVICES.md#limits-of-every-device) [Javis Codex provider notes](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/codex.md#collection-sources)

To read another sign-in, open Codex under **Settings → AI Tool Limits** to check and confirm an existing Codex profile. [Profile setup](WINDOWS_CODEX_PROFILES.md)

To use a proxy for quota checks, open **Settings → General → Advanced → Network proxy**. [Proxy routing](WINDOWS_CODEX_PROXY.md)

![Current Codex Limits with the session, weekly, and model meters.](assets/windows-final-limits.jpg)

[Earlier window capture](assets/windows-codex-limits-dark.jpg)

[Original test capture](assets/windows-codex-limits.jpg)

[Light theme and current replay](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_SETTINGS_LIMITS_VISUAL.md)

## Reset forecast

**Settings → AI Tool Limits → Codex → Reset forecast** adds a line below the Codex limits with the forecast of codex-resets.com: a scheduled reset, a chance in percent, a signal, or none. Point at the line for its source, how long it is valid and the last reset. A click opens the website. The Codex card in the Edge Dock shows the same line. The data comes from a third party and not from OpenAI.

It is off until you turn it on. While it is on, the app asks codex-resets.com when the Limits page is open or the Edge Dock has a Codex item. It asks at most every 15 minutes, or sooner when a forecast ends before that. After a failure it keeps the last result, says so, and waits from 30 seconds up to 15 minutes before it asks again. The request has no account, usage or device details, only what every web request shows, such as the network address.

`node benchmarks/codex_reset_forecast_reference.cjs <v0.114.0 source folder>` reads 22 generated answers with Javis’s own reader. The Rust tests read the same answers and expect the same result. I sent no request to the website for these checks.

## Compare with Javis

I sent the same synthetic App Server replies to the Rust app and to Javis v0.108.0’s provider code. The five-hour, weekly, and named model windows agreed on the reported totals and reset timestamps. I also checked a weekly-only reply without a reset time, a failed refresh, and a successful reply with no quota windows.

| Window | Javis used | Rust remaining |
| --- | ---: | ---: |
| 5 hours | 35% | 65% |
| 7 days | 20% | 80% |
| Named model, 5 hours | 16% | 84% |

I let the five-hour window reset while the page was open. Its old percentage disappeared, and the weekly row stayed visible. I quit while a test App Server was stuck and verified its process exited with the app. I also checked that the installed Codex accepted the request and returned a quota error from an isolated, signed-out profile. Javis also supports OAuth and managed accounts. Account history and switching have separate checklist entries. [Quota replay data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_codex_limits_results.json)

## Large Windows replay

I ran the 3,160-session replay on Windows build 26300 with the same Tokscale executable in both apps. Each app ran eight fresh-profile starts, eight existing-profile starts, and two groups of eight live updates. Today totals matched at all 16 updates. The Rust replay also checked Yesterday, This Month, and Last 30 Days. The replay stayed on Home, so it measures the normal usage path.

| Measure per app | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today, median of 8 | 4.83 s | 3.70 s |
| Existing profile to Today, median of 8 | 1.80 s | 0.23 s |
| New turn to Today, median of 16 | 2.70 s | 2.01 s |
| Fresh profile to history, median of 8 | — | 11.56 s |
| Existing profile to history, median of 8 | — | 0.23 s |
| Private memory, open, median of 2 runs | 738 MiB | 122 MiB |
| Private memory, hidden, median of 2 runs | 593 MiB | 124 MiB |
| Open CPU, both 20-second samples | 0.376 / 0.611 CPU-s/min | 0.000 / 0.000 CPU-s/min |
| Hidden CPU, both 20-second samples | 1.225 / 1.317 CPU-s/min | 5.270 / 5.405 CPU-s/min |

Today readiness uses visible text in Javis and the corresponding render event in Rust. Private memory includes the app and its child processes. The CPU rows show each of the two 20-second samples, expressed in CPU-seconds per minute. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_codex_limits_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_codex_limits_rust_results.json) · [Replay setup](../benchmarks/README.md#repeat-the-replay)
