# Android Hub snapshot

The Windows prototype can serve its usage totals to the existing Token Monitor Android app. The Hub is off by default and starts and stops with the Windows app. [Android v0.108.0 r1](https://github.com/The-Minion-oOo/token-monitor-android/releases/tag/android-v0.108.0-r1)

## Try it on Windows

From the extracted Windows preview folder, start the app from PowerShell 7. Set a separate, strong Hub secret for this test. [Windows preview setup](WINDOWS_PORTABLE.md)

```powershell
$env:TOKEN_MONITOR_RUST_HUB_SECRET = Read-Host 'Hub secret' -MaskInput
.\token-monitor-rust.exe --hub
Remove-Item Env:TOKEN_MONITOR_RUST_HUB_SECRET
```

The default address is `http://127.0.0.1:17324`. A local Android emulator can reach it at `http://10.0.2.2:17324` through the Android app’s primary Wi-Fi address option.

For a separate device, pass `--hub-bind` with an explicit private or Tailscale IPv4 address and port. Put that address and the same secret in a separate Android test pairing. Prefer Tailscale. Use the Wi-Fi option only on a trusted private network.

## Data shared

- One Windows device with Today, This Month when the local days are available, All Time, and daily usage from retained history.
- Live stats while Android has a stream open. The Hub marks the last good counts as stale when a scan fails or the data expires.
- The Android app’s **DAY**, **MONTH** → **This month**, and **TOTAL** views show tokens, estimated USD, and unpriced tokens when the Windows scan has verified the selected range. Open **Models** for the combined breakdown or choose a tool under **Tools** to see just its models. Use **Refresh prices** in one of the corresponding Windows views to update the catalogs. [Cost coverage](WINDOWS_HISTORY.md#all-time-and-estimated-cost)
- The Hub shares aggregate token counts without local project names, session details, or raw logs. Subscriptions are empty.
- Paired clients receive model identifiers, including custom model aliases, in the model breakdowns. Labels that fall outside the supported model identifier format and rows beyond each tool’s limit are combined under **Other models**.

Android can check the Hub identity before pairing. All usage reads and the live stream require the bearer secret. This milestone serves read-only data from the Windows collector. [Desktop Hub API](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/API.md)

## Live updates and recovery

Android opens a fresh stream with a complete snapshot. After that, clients that request stream v4 receive smaller token changes or freshness updates when possible. Each update identifies the snapshot revision it applies to. Older clients continue to receive complete stats.

Reopening a connection loads the latest complete snapshot, including changes recorded while the phone was disconnected. If a subscriber falls behind, its next complete stats frame restores its baseline. At calendar rollover the old stream ends, and a new connection waits for verified usage from the new day. [Live sync issue](https://github.com/The-Minion-oOo/token-monitor-rust/issues/7)

The Windows benchmark compares the two Hubs using the same synthetic logs and one stream subscriber. [Benchmark results and replay](WINDOWS_HUB_BENCHMARK.md)
