# Devices and usage in the Windows Hub

Open **Settings → Multi-device Sync**. **Devices** lists the devices on the Hub this PC hosts or connects to, with the number online. This device comes first, then online devices by their last sync, then offline ones. Each row shows the name, system, app version and last sync. Point at the name to see its ID and Today usage. Device IDs keep two machines with the same name separate.

**Device ID** below the list names this computer on every Hub. It starts as a random ID, and other devices then see the name of the computer, as in Javis’s app. An ID you choose is shown instead, so set one if the devices with the Hub’s secret shouldn’t see the computer’s name. If a device on the connected Hub or on this app’s own Hub already has the ID, the app refuses it.

After a change, each Hub that gets this computer’s usage removes the device with the old ID, so nothing counts twice. If a Hub can’t be reached, the app tries again, and Settings says so until it is done. **Stop trying** ends that, and you can still remove the old device from the list. Your sharing choices stay. Session titles are sent again only to the connected Hub. For other saved Hubs, turn them on again. The terminal agent uses the same ID from its next start.

A version from before this choice sends under the random ID. If you go back to one, it still knows your saved Hubs, but the Hub then counts this computer under both IDs. Remove the device with the chosen name there. When you return to a newer version, it takes up your chosen ID again and removes the device with the random one.

Each upload also names the type of the computer, such as laptop, desktop or server. The app reads it from the firmware on Windows and Linux, and from the model on a Mac. A Hub keeps the last type when an upload has none, and a type it doesn’t know is shown as a computer.

Choose **Remove** on an offline device, then **Confirm removal** within three seconds. The combined total updates when the Hub removes that device. Its old upload revision receives `409`. The Hub still accepts full snapshots from producers with the shared secret, including uploads still in flight. The built-in Windows collector stays on the device list.

A stale device’s current usage still contributes until its reported period ends. The Hub uses the producer’s period end time when supplied and falls back to the UTC date of the report for older producers. A quota-only update preserves the previous usage and its period. Project aggregation has its own checklist step. [Javis device aggregation](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/usage.js)

## Usage of every device

While this computer hosts a Hub or is connected to one, the total at the top counts every device on it, as in the original Token Monitor. So do Home, Tools, Models, Devices, Trends, the tray, the bubble and the usage totals in the Edge Dock. The header says so, as in **TOTAL TOKENS · 3 DEVICES**. If you already use a Hub, these totals grow with this version.

- This computer always counts with its own reading, so its numbers never wait for the Hub, and what the Hub has of it isn’t added again.
- Another device counts with what it reported last, also after it went offline, until the day or month of that report ends. Its All Time stays.
- While the Hub is away, the last numbers still count, and a line under the total says how old they are. After a start without the Hub, only this computer counts, and the line says that.
- If a device didn’t report the chosen range, the total says **Usage from available devices**, also in the tooltips of the tray, the bubble and the Edge Dock. Today, This Month and All Time use the totals each device reports. Other ranges and the activity calendar may need the daily history. For a connected Hub, turn on **Download Hub history for all-device views and exports** in **Settings → Multi-device Sync**. This starts off for each Hub. The Hub this computer hosts uses the history it already has.
- A tool that this version doesn’t know is in the total and under **Unclassified** in Models, but not in Tools.
- Sessions, Projects and Home list the work of every device, as far as it shares it. In the separate Dashboard, a click on a device shows only that one, and another click in Live Flow shows all of them again. The live rate in the footer includes the other devices unless I turn off **Include other devices in the live rate**, and a live rate item on the Edge Dock has its own **Device source**. The title bar’s average rate combines the timed tokens and elapsed time reported by devices in the current view.

A device is one ID. If two apps on one computer send to the same Hub under two IDs, or an agent inside WSL sends what this app reads there already, that usage counts twice. Turn one of them off, or give both the same source.

Exports and Discord have their own choice. [Manual exports](WINDOWS_MANUAL_EXPORTS.md#devices)

## Limits of every device

Each device sends the limits of the providers that are turned on there. The Hub keeps the last ones of each device and shows one reading per account, the newest. When a device goes offline, its last reading stays and is marked **Stale**, also when the provider is off on another device. A reading that is more than ten minutes old, or older than two checks or uploads, is stale too.

The **Limits** page, Home, the Dashboard, the tray and the Edge Dock show the accounts of the other devices beside those of this computer, for the providers that are turned on here. What this computer read itself stays as long as it is current, whatever another device sends. A reading with a time in the future counts from the moment it arrived. A stale reading stands in only while a provider has no current one, and the tray and the Edge Dock never warn about it. This works with the Hub in this app and with one from the original Token Monitor. **Show source** in **Settings → AI Tool Limits** adds the name of the device, and **Mask account emails** also covers addresses the original app sends.

This app sends the plan, the quotas and what is left of balances, their reset times, when saved resets expire, and the time of the reading. If the last check failed, it says so. What was spent goes along only when [Spend from balances](WINDOWS_SAVED_HUBS.md#share-local-usage) is on for that Hub, which it isn’t at first. Javis’s app sends it by default. What another device sends is shown here without a choice. It never sends a saved key, a sign-in, an email address or the name of a saved account. Text with an address in it is left out, also in full-width letters.

Each account goes out with a key that looks random but isn’t secret. For many providers it is worked out from the account’s ID or email address, so somebody who already knows the address can check whether that account is on the Hub. The original app also sends the email address itself, and a Hub passes it on to every device that has its secret. I kept that so both apps can share a Hub. Give the secret only to devices that may see it.

Two accounts of one provider get a key of their own when the provider doesn’t say whose they are, so the same account on two computers can then show up twice. If a reading doesn’t name its account, as with Claude, it is taken for the same account as another device’s, unless their limits reset at different times. The two then stand side by side.

A computer that shares its usage through the headless agent sends no limits to another computer’s Hub. The app’s own Hub has them either way.

I ran the limits code of the original app, v0.113.0, against this one with 8,000 generated sets of devices, and both gave the same result. I also sent its uploads to this Hub, followed the live stream with its reader, and sent this app’s limits to its Hub and back.

## Windows replay

I checked the Windows receiver, the authenticated device and stats routes, and the health device count against the Rust and Javis v0.108.0 Hubs. The v4 subscriber and the receiver’s default stream followed the same Today totals on both Hubs.

| Step | Today tokens | Devices |
| --- | ---: | ---: |
| Local fixture | 350 | 1 |
| First producer | 450 | 2 |
| Second producer with the same name | 490 | 3 |
| First producer reports 110 tokens | 500 | 3 |
| Quota-only update | 500 | 3 |
| Remove the first producer from the Windows receiver | 390 | 2 |
| First producer returns with a full snapshot | 510 | 3 |

I checked that the removed device’s old revision received `409` before the full snapshot returned it to the list. Both Hubs kept the legacy producer’s 40 tokens, including 13 output tokens and 27 unclassified tokens, and its $0.01 reported cost. The Javis fixed-clock replay and the Rust clock tests exercise the 40-minute stale threshold and the end of Today and This Month. Rust omits an expired period when no devices have current data for it. [Windows replay script](../benchmarks/windows_multi_device_hub.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_multi_device_hub_results.json)

## Windows usage regression

I reran the 3,160-log Codex and Claude Code workload on Windows build 26300 with the Hub off. Both result files record the same Rust executable and pinned scanner. [Rust build commit](https://github.com/The-Minion-oOo/token-monitor-rust/commit/7552368a838b78a5df1f136e4d8b07b86952a366)

| Measurement | Result | Samples |
| --- | ---: | --- |
| Cold usage ready | 3,607 ms median | 2 starts |
| Warm usage ready | 233 ms median | 2 starts |
| Live usage update | 2,028 ms median | 4 edits |
| Dashboard private memory | 139.8 MiB | 5-second interval |
| Hidden private memory | 142.3 MiB | 5-second interval |
| Hidden CPU | 26.7 CPU seconds per minute | 5-second interval, extrapolated |

[Raw Windows benchmark](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_multi_device_hub_legacy_rust_results.json) · [Benchmark runner](../benchmarks/windows_baseline.py)
