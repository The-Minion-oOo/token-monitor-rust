# Windows Home

![Windows Home with quota windows, model shares, and current and recent sessions.](assets/windows-home-rows/rust-home-rows.jpg)

[Home header comparison](assets/windows-matched/home-rust-after.jpg) · [Previous visual pass](assets/windows-final-home.jpg) · [Original window capture](assets/windows-home.jpg)

Home puts **Day**, **Month**, and **Total** in the title row. Select the active middle tab for more ranges. The **Home** button at the bottom goes to the next view, and the arrow beside it opens the list of views. **Refresh** appears beside the settings button. **Refresh prices** is under **Settings → Collection → Models and pricing**. The limits panel shows the percentage and reset countdown for each current window of the providers that are on. Its heading says whether that is what remains or what is used. A reading that couldn’t be refreshed stays on Home with **Stale** and its age, until its window resets. Select the panel to open **Limits**. Choose the panel's **Limits display** under **Settings → Main**. Default uses compact meters, Text uses the readings alone, and Progress bars puts the meters below the readings. [Home limits displays](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#windows-home-limits-display) [Home limits comparison](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#home-limits-panel)

Select **Models** to open the model breakdown and costs for the selected usage range. Select a session on Home to open its details. Local Codex, Claude, CodeBuddy and WorkBuddy activity comes from their transcripts. A running or waiting session shows its context window or prompt cache, and a recently finished one shows a check. The sessions that a session started count with it in one row. [Home rows comparison](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#home-model-and-session-rows)

**Tools** and **Devices** list what was used in the selected range, the most tokens first, with each one's share of the total. An offline device is dimmed. While the Hub is away, its other devices keep their last numbers until the day or month ends. **Tools**, **Models**, **Activity** and **Trends** count every device on the Hub. [Usage of every device](WINDOWS_HUB_DEVICES.md#usage-of-every-device) **Subscriptions** shows the payments of the next 30 days on a line and lists the first three. It appears once a subscription or top-up is saved. Select any of the three to open its view. While the [system monitor](SYSTEM_MONITOR.md) is on, **System** can show the last minute of the computer here. [Comparison with every section](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#windows-home-sections)

Open **Settings → Main** to choose the default usage range and which sections appear. Use **Up** and **Down** to change their order. **Sessions** is a section like the others. In a layout saved before that, it keeps its place above the first visible activity section. **Tools**, **Devices** and **Subscriptions** follow the sections of a layout saved before they were added. A new profile, or one whose layout was never changed, starts with **Tools** and **Devices** hidden, as Javis does. With every section turned off, Home offers a button back to these settings. **Tool rows**, **Model rows**, **Session rows** and **Device rows** each accept 1 to 50. Devices start with four rows and the others with five. Active sessions can appear beyond the recent-session count. **Session display** chooses between **Compact**, which keeps details for active sessions, and **Detailed**, which gives every session its model, effort, age and context. Select **Save layout** to apply the changes. **Open View → Home** in the tray menu opens the saved range. Switching ranges on Home is temporary.

![Home layout with the Progress bars choice selected](assets/windows-matched/limit-display-setting-rust.jpg)

[Earlier Home row settings](assets/windows-matched/home-rows-settings-rust.jpg)

[Earlier Main layout](assets/windows-final-main-settings.jpg) · [Previous window capture](assets/windows-settings-main.jpg)

[Original test capture](assets/windows-home-settings.jpg)

Limits, model breakdown, sessions, activity, trend, and subscriptions are enabled on a fresh profile. The total and its cost are always above them. **Limits** is one switch for the quota rows on Home. If you had hidden **Usage summary** and kept the limits, they stay above the other sections. Model breakdowns are available for every range while the logs of its days can still be read.

Home activity shows the current calendar month and the previous 11 months in one row of weeks. Scroll sideways to see older dates. Select a tile or the active-day count to open Dashboard Activity. The trend shows up to 45 days with usage, includes Today, and stays on the same dates when you switch the Home summary range. Focus the line and use the arrow keys, Home, or End to read a date's total. [Latest activity capture](assets/windows-home-activity/rust-home-activity-wide.jpg) · [Home activity comparison](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#home-activity-and-trend)

From December 15 to January 31 the app offers the yearly recap once there are at least seven active days in the year. A small dialog asks first. **Play** opens the recap in the Dashboard. **Later** puts a card at the top of Home, which stays until I play or close it. During these weeks the tray menu lists the recap under **Open View** too. The answer is saved for each year in the app’s own data folder, so the dialog doesn’t come back after a restart. The days are counted from this computer’s history, and from the devices on a Hub once the Dashboard has read theirs. [Yearly recap](WINDOWS_RECAP.md)

## Compare with Javis

I set the order and visibility in a separate profile of Javis v0.108.0 and restarted it. Its Home sections came back in the saved order. The range setting changed the middle tab to Last 30 Days, and the app reopened on the previously viewed Today range. Javis puts its chart and heatmap in one Activity section. [Javis settings](https://github.com/Javis603/token-monitor/blob/v0.108.0/README.md#settings)

In Rust I put Usage trends first, hid Model breakdown, enabled Activity calendar, and saved Last 30 Days as the default. I switched to Today, quit, and started the app again. Home opened on Last 30 Days with the saved sections. Both apps showed 38,780 tokens for that range on the same generated logs. [Activity fixture](../benchmarks/windows_activity.py)

## Large Windows replay

I repeated the 3,160-session benchmark on Windows 11 build 26300 using fresh profiles and the pinned Tokscale scanner. Rust used its default Home layout. Both apps completed eight fresh starts, eight starts with saved profiles, and sixteen live updates. All Today totals matched the fixture. The Rust replay also checked Yesterday, This Month, and Last 30 Days.

| Median | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today | 4.68 s | 3.41 s |
| Existing profile to Today | 1.95 s | 0.24 s |
| New turn to Today | 2.69 s | 1.97 s |
| Private memory, open | 736 MiB | 123 MiB |
| Private memory, hidden | 598 MiB | 125 MiB |

The open sample compares the Javis dashboard and Rust Home, including child processes. In two 20-second hidden samples, Javis used 1.36 and 0.75 CPU-seconds per minute. Rust used 5.83 and 6.54. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_home_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_home_rust_results.json) · [Replay setup](../benchmarks/README.md#repeat-the-replay)
