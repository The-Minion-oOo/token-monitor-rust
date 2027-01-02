# Saved Hubs on Windows

Open **Settings → Multi-device Sync** and set **Sync method** to **Connect to a hub**. Enter a name, the Hub URL and its secret, then choose **Save**. That is all: the page then shows the name of the Hub, **Connected** and the last upload. The connection resumes when the app starts and comes back by itself after an interruption. Choose **Local only** to turn it off. Saved Hubs and their secrets stay for the next time.

Switch between saved Hubs with the **Hub** menu, or choose **Add Hub…** there. **Change connection** edits the selected Hub and offers **Remove Hub** when another one is saved. Editing a Hub at the same address can keep its existing secret. Enter a fresh secret when changing the address. Windows protects each saved credential for the current user, with the saved profile ID and address bound to it. [Windows Data Protection API](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata)

**Second URL** is optional. Enter the home and the Tailscale URL of a Hub, in either order, and the computer uses whichever answers, at home and away. The computer that hosts the Hub must be open on both networks, as **Allow my phone to connect** does it. Both URLs must start with `http://`. When a connection ends, the computer asks both addresses again. If the network goes silent without ending the connection, this can take a little over a minute.

Another device can have the same home address in a different network. So with two URLs, the secret goes to a home address, and to any second one, only after the Hub there has proven that it knows the secret, without sending it. The Hub has to prove itself again when the connection ends, when this computer reaches the address in another way, and when nothing came for 40 seconds, such as after sleep. This needs the Hub of this app and a secret of at least 26 characters, as the app makes them. The Hub of Javis’s app can’t prove it, so use only its Tailscale URL. A second URL can be added, changed or removed without entering the secret again.

The receiver clears the old usage when a switch succeeds. Removing a Hub connects to the first remaining one, like Javis v0.108.0. A saved secret rejected by the Hub pauses automatic reconnect until you choose **Connect** or save a new secret. Other replies, such as a proxy page while the Hub restarts, are retried, and the panel names the last failure. Redirects are never followed. [Javis profile behavior](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/hubProfiles.js)

## Share local usage

**Share local usage with this Hub** is part of the form for a Hub. It is on for a new Hub, and nothing is sent before **Save**. A Hub saved in an earlier version keeps its choice. Later the same switch stands under **This device**. It sends the available Today, This Month and All Time totals collected on this computer, and the totals of each day by tool for up to 370 days. It also sends the limits of the providers that are turned on. The days follow once the app has read them. Those of this year have their costs too, where the app has verified them. The archive of earlier days has none. **Lifetime usage history** under **Additional sync** starts off. It also sends older days, the models and costs of each day, and the activity totals. The Windows version, the processor type and the app version go along too. [What is sent of the limits](WINDOWS_HUB_DEVICES.md#limits-of-every-device) After a new address or secret, the switch in the form decides whether that Hub gets the usage. The choices under **Additional sync** start off again.

**Sync upload frequency** starts on **Live**, which sends each change. With 10, 20 or 30 minutes, the first summary goes out at once and later changes wait for the next slot. A new connection or a different sharing choice is sent right away. Only a summary with every total counts for the slot, so an early one without This Month or All Time is replaced as soon as those scans finish. If the Hub already has a summary from this computer, the first upload after a start, a price change or a source change waits up to 90 seconds for them. A summary the Hub rejects is tried again with growing pauses of up to a minute.

Disable the option to stop uploads. The totals already shared stay on the Hub until it removes the device, and shared names are taken back. [Windows sender replay](../benchmarks/windows_hub_usage_sender.py)

With local usage sharing on, open **Additional sync** and turn on **Session usage** to send the number of tokens of each session. Hubs with daily support receive the current day and the previous 30 days. Older compatible Hubs receive Yesterday, This Week, Last 7 Days and Last 30 Days. The Hub receives opaque session identifiers. The sessions of today and this month also go along with the totals, so a phone shows them without reading those ranges. That part is limited to 384 KiB, the latest sessions first, and says how many are left out. The Hub shows at most 384 KiB of them for all devices together, so that a phone can read its answer. [Session sender replay](../benchmarks/windows_hub_session_sender.py)

**Spend from balances** is off by default, also for a Hub saved in an earlier version. It adds what was spent from each balance today, in seven days, this month and in total, and since when the total counts. What is left of a balance goes along with the limits either way. The Hub of this app has the same choice under **Additional sync**, and the terminal agent asks for it in setup. Javis’s app has no such choice and sends the spend with the limits.

**Session details** is off by default and needs **Session usage**. It adds when each session started and was last used, its models and cost, the number of calls, the kinds of its tokens and the time its replies took. For the sessions Home follows, it also says whether they run, wait for an answer or have ended their turn, how full the context is, the last model with its effort, and how long the prompt cache lasts. A subagent names its parent by the same kind of opaque identifier. Someone who turned on session usage in an earlier version still sends only the token counts until they choose this too.

**Project names** is off by default and needs **Session usage**. It adds the name of the project to each session, and the tokens of each project by tool for today, this month and All Time. With **Session details** on, the models and the cost of each project go along too. Folder paths are never sent. The project list of All Time is limited to 192 KiB and the other two to 96 KiB each, the most used projects first. A list is marked as incomplete when some are left out.

Turning **Spend from balances**, **Project names** or **Session details** off takes them back with the next upload. If session or usage sharing ends, the address or secret changes, or the saved Hub is removed, the Hub gets one last summary with the totals and limits of that moment and without spend, sessions and names. Windows keeps this job, with the credential encrypted, until a Hub has confirmed such a summary. It tries again when a connection starts, and otherwise after 15 seconds at first and at most an hour later. **Additional sync** says so until it is done and offers **Retry now** and **Stop trying**. After choosing another sync method, **Remove project names** does the same for every saved Hub that still holds some.

**Session titles** is off by default. Turn it on for a saved Hub that allows title sharing, then confirm, to send the titles of sessions. They come from the index of Codex and from the logs and databases of the other tools, as Sessions shows them. A title that is only the first prompt isn’t sent. Prompts, previews and transcripts stay on this computer. Titles of Codex need a single Codex source. If the Hub turns titles off later, it keeps getting the summary without them at the chosen frequency, and the panel says so.

Turn off title sharing to remove these titles from that Hub. Turning off its session or usage sharing, changing its address or secret, or removing the saved Hub also requests removal. Windows keeps a pending cleanup for the original connection if the Hub is unavailable, and **Retry title removal** tries it again. After choosing another sync method, **Additional sync → Remove shared titles** does the same for every saved Hub that still holds titles. [Title sender replay](../benchmarks/windows_hub_title_sender.py)

## Windows replay

I used separate loopback Rust and Javis v0.108.0 Hubs with different credentials. The saved Rust Hub reported 350 and 560 Today tokens. The Javis Hub reported 100, 210 and 390. The local Windows Hub stayed at 770 tokens while the remote profile changed.

I switched to Javis while the receiver was retrying the Rust Hub, restarted into the saved Javis connection and checked that an explicit disconnect survived restart. Both cross-used secrets were rejected. A rejected saved secret stayed paused after a new launch. After removing the saved profiles, the list stayed empty on restart. The Windows tests also check that a failed save keeps the existing selection and that a profile rejects a protected credential copied from another profile. [Replay script](../benchmarks/windows_saved_hubs.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_saved_hubs_results.json)

## Windows usage regression

I reran the 3,160-log Codex and Claude Code workload on Windows build 26300 with no saved Hubs in the benchmark profiles. Both raw files record the Rust executable built from `4abdaf931f508213dfc14d7f9022612506190851` and the pinned scanner.

| Measurement | Result | Samples |
| --- | ---: | --- |
| Cold usage ready | 3,576.5 ms median | 2 starts, 3,397 and 3,756 ms |
| Warm usage ready | 255 ms median | 2 starts, 247 and 263 ms |
| Live usage update | 1,950.5 ms median | 4 edits |
| Dashboard private memory | 139.9 MiB | 5-second interval |
| Hidden private memory | 140.8 MiB | 5-second interval |
| Hidden CPU | 18.9 CPU seconds per minute | 5-second interval, extrapolated |

[Raw Windows benchmark](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_saved_hubs_legacy_rust_results.json) · [Benchmark runner](../benchmarks/windows_baseline.py)
