# Projects from a Windows Hub

Open **Settings → Multi-device Sync**, connect to a Hub, and open **Hub projects**. Choose **Today**, **This month**, or **All Time**, then choose **Show Hub projects**. The view combines shared rows with the same project label and shows their tokens and reported cost. A coverage note appears if a device has withheld a report or sent only part of it.

The Hub accepts project reports from connected producers. It reads an inline project rollup when supplied and can derive recent projects from shared session labels. This computer only sends its own project names to a saved Hub after you turn on **Project names** under **Additional sync**. The Hub that this app hosts never names the projects of its own computer. [Sharing local usage](WINDOWS_SAVED_HUBS.md#share-local-usage)

The Dashboard shows the same projects next to the ones of this computer. Choose another device or **All devices** there, and a workspace lists the tokens of each device. All Time combines a device’s own project list with its sessions of this month, so the page marks it as partial.

For All Time uploads, a producer declares a project revision in its device report. It sends each page to `/api/all-time-projects` with the Hub secret. Readers see the page set once all pages arrive and the digest matches. A newer complete set replaces the older set. An overlapping inline report is shown with an incomplete note. Turning off project sharing or removing the device clears its pages. [Javis project page contract](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/projectPages.js)

## Windows replay

I sent the same project reports to the Rust and Javis v0.108.0 Node Hubs and connected the Windows receiver to both. The reference project client generated the page revisions. Both Hubs returned the same rows and coverage.

| Check | Atlas tokens | Beta tokens | Coverage |
| --- | ---: | ---: | --- |
| Today | 14 | | Complete |
| This Month | 42 | | Complete |
| All Time before the second device’s pages | 100 | | Partial |
| Both All Time pages arrive | 140 | 20 | Complete |
| Replace both pages | 155 | 22 | Complete |
| Shared inline report overlaps the pages | 130 | | Partial |
| The second device disables project sharing | 100 | | Partial |
| Remove the second device | 100 | | Complete |

I verified that the unpublished page set was unavailable, the old revision was rejected after replacement, and a wrong Hub secret returned `401`. I added a local 350-token fixture and checked that the device response included its usage with no project name or workspace path. The Rust tests also check the digest, the page lease, and the upload baseline after sharing is disabled. [Windows replay script](../benchmarks/windows_hub_projects.py) · [Raw results](../benchmarks/windows_hub_projects_results.json)

## Windows usage regression

I reran the 3,160-log Codex and Claude Code workload on Windows build 26300 with the Hub off. Both result files record the same Rust executable and pinned scanner. [Rust build commit](https://github.com/The-Minion-oOo/token-monitor-rust/commit/60303d6bcc8078aaa808ffd35ba6661126b4d7f4)

| Measurement | Result | Samples |
| --- | ---: | --- |
| Cold usage ready | 3,561 ms median | 2 starts |
| Warm usage ready | 234.5 ms median | 2 starts |
| Live usage update | 1,985 ms median | 4 edits |
| Dashboard private memory | 141.9 MiB | 5-second interval |
| Hidden private memory | 142.1 MiB | 5-second interval |
| Hidden CPU | 30.2 CPU seconds per minute | 5-second interval, extrapolated |

[Raw Windows benchmark](../benchmarks/windows_hub_projects_legacy_rust_results.json) · [Benchmark runner](../benchmarks/windows_baseline.py)
