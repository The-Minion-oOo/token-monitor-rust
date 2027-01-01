# Android Hub snapshot

The Windows app can share its usage totals and limits with the existing Token Monitor Android app. The Hub is off by default. [Android v0.108.0 r1](https://github.com/The-Minion-oOo/token-monitor-android/releases/tag/android-v0.108.0-r1)

[Current Windows settings](assets/windows-settings-sync.jpg)

## Pair from Windows Settings

1. Open **Settings** from the Windows tray, expand **Multi-device Sync**, and set **Sync method** to **Host hub on this device**. In Preview 5, select an address and choose **Start sharing** instead. In Preview 4 the tab is named **Android Sync**. The Hub starts on an address that only this PC can reach.
2. Under **Address**, select the Tailscale IPv4 address if the PC and phone are on the same tailnet. For trusted home Wi-Fi, select the PC’s private network address. The choice applies at once, and the list keeps up with your networks. Leave the port at 17324 unless it’s already in use. **Save** appears after a change of the port.
3. In the Android app, open **Settings → Connection → Add Hub**. Enter the Hub address shown on Windows. On Windows, choose **Show** or **Copy secret** and enter that value in Android. For the Wi-Fi route, turn on **Use Wi-Fi as the main Hub address**.

The button with the small squares beside the address opens **Pair phone**, a QR code with the address and the secret. It is made on this computer and closes when the window loses the focus, the address changes or the secret is regenerated. Keep it private, because anyone who photographs it can read the usage until the secret changes. It appears for a private or Tailscale address and for a public HTTPS address, not for one that only this PC can reach. The code has the format of [my proposal for Token Monitor](https://github.com/Javis603/token-monitor/pull/1596). The released Android app can’t scan it yet. [Scanning in the Android app](https://github.com/The-Minion-oOo/token-monitor-android/issues/207)

While hosting is on, restarting the app opens the Hub on the saved address again. If that address isn’t available yet, the Hub waits and starts once it is. If a new port or address can’t be opened, the panel says why and the running Hub stays on its current one.

Choosing another sync method stops the Hub and disconnects clients. Choosing **Host hub on this device** again keeps the port and secret but always starts on 127.0.0.1. Select the Tailscale or network address to share it again.

Windows Data Protection protects the secret under the current user account. **Copy secret** keeps it out of the Windows clipboard history and cloud clipboard. On macOS and Linux it asks clipboard managers not to keep it, and macOS may still pass it to your other Apple devices. **Regenerate** revokes the existing secret, so pair again with the replacement. If the saved settings are damaged, hosting sets up a new secret and keeps the old file beside it. If they’re only locked by another program, the secret stays and you can choose the method again. [Windows preview setup](WINDOWS_PORTABLE.md)

**Additional sync → Allow devices to sync session titles** is off by default. Turning it off again removes the titles this Hub holds.

Under it, **Spend from balances** adds what this computer’s balances spent to its limits. It starts off too, and turning it off takes the amounts back at once. Three more choices are for this computer’s own sessions, and all of them start off. **Session usage** adds the token count of each session of the last 31 days under an opaque identifier. **Session details** adds the times, models, cost and parent of each. **Project names** adds the names of projects and the tokens of each one, without folder paths. The models and cost of a project need **Session details** too. All four are the same choices as for a [saved Hub](WINDOWS_SAVED_HUBS.md#share-local-usage). While **Session usage** is on, the Hub lists this computer under its own device ID, as it does when the terminal agent sends the usage, and counts it once. Turning it off removes the sessions and names from the Hub at once.

### Behind an HTTPS reverse proxy

**HTTPS reverse proxy** in the same panel is off until I enter an address. It is for a proxy that already runs on this PC, with its own certificate.

1. Forward the proxy to `http://127.0.0.1:17324`, or the port in the panel, and let it pass `/api/stats/stream` on without buffering.
2. Enter the proxy's address, such as `https://hub.example.com`, and choose **Save**.

The Hub then listens only on this PC, and the panel shows only the HTTPS address for pairing. Devices still need the shared secret. Only the proxy's HTTPS port has to be reachable. Don't open the Hub's own port to the internet, because it is plain HTTP.

The address takes a host name and an optional port. If the saved one is damaged, the Hub doesn't start until I correct it. After I clear the field, the Hub stays on this PC until I choose another address and save. [Javis configuration](https://github.com/Javis603/token-monitor/blob/v0.113.0/docs/configuration.md)

I tested this with generated settings on this PC, not yet through a real proxy.

For an Android emulator on this PC, choose the loopback address and enter `http://10.0.2.2:17324` on Android, with your own port if you changed it.

[Pairing comparison and preview 4 benchmark](WINDOWS_PREVIEW_4.md)

## Command-line setup

For an isolated command-line test, start the app from PowerShell 7 with a separate secret. Command-line options apply to that launch.

```powershell
$env:TOKEN_MONITOR_RUST_HUB_SECRET = Read-Host 'Hub secret' -MaskInput
.\token-monitor-rust.exe --hub
Remove-Item Env:TOKEN_MONITOR_RUST_HUB_SECRET
```

The default address is `http://127.0.0.1:17324`. A local Android emulator can reach it at `http://10.0.2.2:17324` through the Android app’s primary Wi-Fi address option.

For this setup on a separate device, pass `--hub-bind` with an explicit private or Tailscale IPv4 address and port. Enter that address and secret in the Android pairing.

## Data shared

- One Windows device with Today, This Month when the local days are available, All Time, and daily usage from retained history.
- Live stats while Android has a stream open. The Hub marks the last good counts as stale when a scan fails or the data expires.
- The Android app’s **DAY**, **MONTH** → **This month**, and **TOTAL** views show tokens, estimated USD, and unpriced tokens when the Windows scan has verified the selected range. Open **Models** for the combined breakdown or choose a tool under **Tools** to see just its models. Use **Refresh prices** in **Settings → Collection → Models and pricing** on Windows to update the catalogs. [Cost coverage](WINDOWS_HISTORY.md#all-time-and-estimated-cost)
- The Hub shares aggregate token counts without raw logs. Sessions, their details and project names of the computer that runs it are only there after you turn them on.
- Limits of the providers that are turned on in the app: the plan, what is left, when it resets, and when it was read. Saved keys, sign-ins, email addresses and the names I give my accounts stay on the computer. The key that stands for an account can be checked against a known email address, and a Hub passes on the addresses that the original desktop app sends. [How the Hub combines them](WINDOWS_HUB_DEVICES.md#limits-of-every-device)
- Subscriptions are the list that the Hub’s devices share. [How they share it](WINDOWS_SUBSCRIPTIONS.md#one-list-on-every-device)
- Paired clients receive model identifiers, including custom model aliases, in the model breakdowns. Labels that don’t look like a model identifier, such as a path or a file name, and rows beyond each tool’s limit are combined under **Other models**.

I fed the same two made-up devices to this Hub and to the one of Token Monitor v0.117.0, and compared every answer that the Android app asks for. The totals, costs, tools, models, days, limits and subscriptions are the same. `/api/stats` leaves out `ageMs`, because `receivedAt` says the same.

Android can check the Hub identity before pairing. Usage reads and the live stream require the bearer secret. Producer uploads use their own authenticated endpoints. [Desktop Hub API](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/API.md) · [Windows producer uploads](WINDOWS_HUB_UPLOADS.md)

## Live updates and recovery

Android opens a fresh stream with a complete snapshot. After that, clients that request stream v4 receive smaller token changes or freshness updates when possible. Each update identifies the snapshot revision it applies to. Older clients continue to receive complete stats.

Reopening a connection loads the latest complete snapshot, including changes recorded while the phone was disconnected. If a subscriber falls behind, its next complete stats frame restores its baseline. At calendar rollover the old stream ends, and a new connection waits for verified usage from the new day. [Live sync issue](https://github.com/The-Minion-oOo/token-monitor-rust/issues/7)

The Windows benchmark compares the two Hubs using the same synthetic logs and one stream subscriber. [Benchmark results and replay](WINDOWS_HUB_BENCHMARK.md)

## When the computer gets a new address

A router can give this computer another address, and the old one to another device. So that a phone can recognize its Hub before it sends the secret, the public health answer can carry a proof. The phone asks for one with a challenge:

`GET /api/health?challenge=<43 characters>` adds `"identity": {"version": 1, "proof": "<43 characters>"}` to the usual answer.

- **challenge** is 32 new random bytes for each request, in base64url without padding.
- **proof** is HMAC-SHA256 with the secret as the key, over `token-monitor-hub-identity-v1`, the challenge and the address the phone called, such as `192.168.1.23:17324`. A line feed stands between the three, and none at the end. The proof is in base64url without padding too.

The phone computes the same and compares. Only a Hub with the secret can answer, and only for its own address, so another device can't pass on an answer of the real Hub. The secret itself is never part of an answer.

Without a proper challenge, the answer is the same as before. It also has no proof if the secret is shorter than the 26 characters that the app makes, because a short one could be guessed from it. The Hub of Token Monitor v0.117.0 doesn't know the challenge and gives its normal answer. Behind a proxy or a forwarded port, the Hub sees another address than the phone, and the proof doesn't match. In all these cases the phone has to ask before it uses a new address.

The proof doesn't encrypt anything. Usage and the secret still travel over plain HTTP on a private network, as before. The released Android app doesn't ask for the proof yet. [Recovery in the Android app](https://github.com/The-Minion-oOo/token-monitor-android/issues/210)
