# Windows usage history

I added Yesterday, This Month, and Last 30 Days to the Windows tray app. Each range shows totals for the tracked tools and a daily usage chart. Today still has the session list. [History issue](https://github.com/The-Minion-oOo/token-monitor-rust/issues/3)

## All Time and estimated cost

Open **All Time** for the lifetime totals of the tracked tools and the estimated USD subtotal. The app scans the available local logs without a date limit, including supported records from before January 2024 and older than the daily archive. Javis v0.114.0 starts All Time on January 1, 2024 by default. Today refreshes first. All Time and its cost then move with Today. [Updates during activity](#updates-during-activity)

Use **Refresh prices** in **Settings → Collection → Models and pricing** to download current pricing catalogs into the Rust profile. **Refresh prices automatically** downloads catalogs when they expire. A new installation turns this on when the first setup is over. An earlier profile keeps its choice, and while it has no prices, Home shows **Get prices**. The download sends nothing about your usage. Usage scans stay offline. The report counts rows with missing, uncertain, or unmatched pricing as unpriced and leaves their USD amounts out of the subtotal. The scanner can return a partial estimate without identifying every uncovered token bucket, so the unpriced count covers the gaps the report can detect. [Windows comparison](WINDOWS_ALL_TIME.md)

Open **Models** in Today, This Month, or All Time for each model’s tokens, estimated USD, and unpriced tokens. This Month shows pricing and model rows when the model scan matches the full month’s saved counts. If an old log was removed and its counts only survive in the archive, the month can still show its token totals. Each tool lists its 128 highest-usage named models. Extra rows and identifiers that look like file paths are included in **Other models**, with their usage and cost kept in the total. [Today and month comparison](WINDOWS_PERIOD_MODELS.md) · [All Time model comparison](WINDOWS_MODEL_USAGE.md)

## Updates during activity

Each Today scan includes the scanner's cost for every model. The app uses the change in Today to update This Month, All Time, and the other ranges that include today. The older days are read again on the collection schedule.

```mermaid
flowchart LR
    Turn["New turn"] --> Today["Today scan with cost"]
    Today --> Check{"Verified price for every model?"}
    Check -->|Yes| Move["Update cost, Month and All Time"]
    Check -->|No| Full["Mark it unpriced and run a full scan"]
```

Usage from a model without a verified price stays in the unpriced count until a full scan checks it. If the readings can't be reconciled, the app runs a full scan. Activity can start these scans at most every 30 seconds. Message counts and active time in the Dashboard also come from the full scan. A scan that keeps failing waits twice as long each time, up to 32 minutes. New activity or **Refresh** still updates Today at once.

![Cost, This Month and All Time were present in 38 of 142 readings before this change and in all 143 readings after it.](assets/windows-live-totals.svg)

Run the [live totals check](../benchmarks/windows_live_totals.py) with a release build and the pinned scanner. It writes generated turns every second, reads a second Hub, and compares the result with a new profile's full scan of the same logs.

```powershell
uv run --with psutil==7.2.2 --with websocket-client==1.9.2 --with jsonpatch==1.33 python -B benchmarks/windows_live_totals.py `
    --exe target/release/token-monitor-rust.exe --hub target/release/token-monitor-hub.exe --scanner tokscale.exe
```

## Saved usage

This Month starts on the first day of the local calendar month. Last 30 Days counts today and the preceding 29 days. The chart keeps a day with zero reported usage distinct from a day whose data is unavailable.

The app can show a saved Today snapshot while checking the current logs when the local date, sources, time zone, and scanner identity match. It updates Today as new turns arrive, then loads earlier dates together in a separate scan. New source activity can interrupt that scan so Today can update first. After 10 seconds of waiting, the scan runs even if usage is still being written. Use **Refresh** to check the current logs and earlier dates again.

By default, the last verified daily counts are kept in the local app profile under `%LOCALAPPDATA%\TokenMonitorRust\usage`. A lower count or explicit zero from Tokscale replaces the saved count for that session and day. When an identifiable session disappears from the source, the archive retains its last verified count for that day. Zed, Amp, Mistral Vibe, Factory Droid and fx keep the whole usage of a session in one record. When the scanner moves that record to another day, its saved count leaves the earlier day, so the session isn't counted on both. This also works after a restart, after midnight, and for an earlier day outside the usual scan. The app then reads that day once more, back to the 400 days it keeps. Until that scan is done, the session can still count on both days. Tokscale can also preserve previously observed turns from compacted Claude Code transcripts. The active archive keeps 400 calendar days. History saved for one set of sources and one time zone has its own scope. The archive contains usage metadata and token counts. [Collection and retention settings](WINDOWS_COLLECTION.md)

If a saved day is damaged, the app renames its file to something like `2026-12-11.unreadable-1.json` in the same folder and rebuilds the day from the current logs. Counts for sessions whose logs were already removed can’t be rebuilt, so that day may show less usage than before. A day with no current logs shows as unavailable. The activity calendar and Sessions note that saved history is incomplete while a renamed file from the last 400 days is there. Delete the file to clear the note. **Clear retained data** leaves it in place. If Windows can’t open a file, or another app version wrote it in a different format, the file stays in place and the app tries again.

## Usage of deleted logs

Claude Code deletes its logs after 30 days by default, so All Time used to shrink with them. The app now saves the usage of every session in `kept-sessions.json`, next to the saved days: its tokens by type, models and costs for each day it was used. To tell sessions and projects apart, the file also has the ID of each session, the IDs of the sessions they came from, and the full path of each project folder. It never saves titles, prompts or replies. The file and its paths stay on this computer. A Hub gets the totals that you already share. If you share sessions too, an archived session goes along like one with a log, with nothing more: its ID only as a code that doesn’t reveal it, and its project only by name, if you share projects.

- A session counts from its log while there is one. A later correction counts too, also one that makes the count smaller. When the log is gone, the saved usage takes its place in Today, This Month, All Time, the date ranges, projects and Sessions, where the row says **Archived**. When the log comes back, it counts from the log again.
- If you stop tracking a tool, the app reads its logs one last time and keeps that usage. If that fails, it tries again. Usage after that isn’t counted until you track the tool again. Today, This Month, All Time and the days in the charts keep what the tool used. Yesterday, This Week, Last 7 Days and Last 30 Days leave it out, here and on a Hub, as in the original app.
- Claude Desktop can save messages without a time. They count in All Time only, also after their log is gone.
- WSL sessions stay counted while their distribution is stopped or after you remove it. The same goes for any tool’s source folder on a drive that isn’t connected, and its sessions aren’t taken for copies of others. A scan that fails or can’t open some folders deletes nothing.
- A session that moves to another day counts there. When a fork or a copy of a deleted session has the same messages, they count once. The app compares what a session gained since the last look with the deleted usage, by day and model:
  - A fork can have only the first part. What it gained is taken off the deleted usage from the first day on, up to the first day that doesn’t match completely. That needs two sessions that began at the very same moment, where one names the other as its origin, or neither names one and both are in the same project.
  - Any other session has to have gained all of the deleted usage, on every day and with every model. It also has to be in the same project, unless one names the other as its origin. It has to be new, or begin earlier than it did at the last look, and not begin after the deleted session.
  - Two forks of the same session never take anything from each other. The same goes for any session, unless one names the other, while a third one that began at the same moment still has its log. The messages they share count in that one.
  - The growth of several sessions is never added up. In doubt, the deleted usage stays. So a copy counts twice if its tool gave the copied messages new times, or if it has only a later part of them.
- If you take out a source folder of a tool, that tool’s sessions that go away with it aren’t kept, because their logs still exist. Turning WSL scanning off does the same for the sessions that only WSL has. Sessions that already show **Archived** stay in both cases, and so do the sessions of other tools and those that were deleted on Windows.
- The first look can have a year or more of logs to read. If that takes too long in one go, the app reads fewer days at a time and goes on where it stopped. New usage is read between two of these blocks, so totals don’t wait for the whole look. If the scan of one tool hangs, the app saves the usage of the others and looks again later.
- The app looks every five minutes while the tools are in use. Usage in the last minutes before a deletion can be missing.
- The file holds up to 32 MiB. Past that, the oldest deleted sessions first lose their separate days and then go away. If sessions that still have a log need more room than that, the file leaves out the oldest of them. A damaged file is renamed like a damaged day, and the app starts over from the logs. If the file can’t be read or saved, the app says so and tries again. A file from a newer version stays as it is and isn’t counted, and the app says that too.
- **Clear retained data** deletes this file too. A second running copy of the app stops counting the deleted sessions with its next report and doesn’t write them back.

Sessions without an ID and Reasonix sessions are kept only when you stop tracking their tool. The terminal agent doesn’t keep deleted usage.

## Large fixture comparison

I reused the 3,160-session Windows fixture, pinned Tokscale scanner, and process-tree sampler from the [desktop baseline](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_BASELINE.md) and the [tray prototype](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_PROTOTYPE.md). The history build also verifies Yesterday, This Month, and Last 30 Days at startup and after every scripted turn.

The benchmark times the expected Today total in the visible window and separately timestamps when the app has data for all three ranges. An existing profile can serve verified saved data before the first live rescan finishes. Earlier runs did not record range readiness. The idle measurements use the desktop app’s dashboard and the Rust Today window. The history build waits for the range data before measuring open idle.

| Median, large fixture | Desktop v0.108.0 | Rust tray | Rust with history |
| --- | ---: | ---: | ---: |
| Fresh profile to Today | 4.54 s | 3.48 s | 3.43 s |
| Existing profile to Today | 1.69 s | 0.61 s | 0.22 s |
| Fresh profile to all range data | — | — | 8.40 s |
| Existing profile to all range data | — | — | 0.22 s |
| New turn to expected Today total | 2.63 s | 1.94 s | 1.94 s |
| Private memory, open | 749 MiB | 116 MiB | 118 MiB |
| Private memory, hidden | 594 MiB | 124 MiB | 125 MiB |
| Idle CPU seconds per minute, open | 0.35 | 0.38 | 0.47 |
| Idle CPU seconds per minute, hidden | 1.11 | 0.00 | 0.02 |
| Highest sampled private memory during updates | 854 MiB | 144 MiB | 144 MiB |

The eight fresh history runs took 3.31–3.53 seconds to show Today, and 8.28–8.85 seconds to make all range totals available. Median sampled process-tree peak from launch through both milestones was 189 MiB. The background history scanner reached 20 MiB after Today was ready.

All 16 scripted turns matched Today and the three range totals across two live runs. Each replay started at 28,000 tokens today, 18,200 yesterday, 210,000 this month, and 553,000 in the last 30 days. The turns added 1,400 to Today, This Month, and Last 30 Days. The yesterday total stayed at 18,200.

Release executable SHA-256 `3a0a0c565eb41efc907bbc2577b8c879d5de8b81cf0ddbd598d3dec25cad366c`. Windows build 26300 and the Tokscale executable hash matched the earlier runs.

## Verification

- Checked the month boundary, inclusive 30-day range, leap day, a saved snapshot from the wrong date, and known zero versus unavailable daily totals.
- Replayed an older Codex session correction from 140 to 30 tokens and removed a second 140-token session log. Yesterday changed from 280 to 170 and retained 170 after restart.
- Opened Yesterday after restarting with the scanner unavailable. The native window showed the saved 170 tokens. This Month charted the saved dates and marked Today as unavailable.
- Confirmed that relative source paths resolve to separate archives when launched from different folders. A scripted turn during initial history loading reached Today in 1.94 seconds.
- Ran formatting, Clippy, the Windows unit tests, and debug and release builds.

## Repeat the replay

Build the release executable on Windows and set `$scanner` to the Tokscale executable from desktop v0.108.0. The replay makes synthetic source logs and uses a separate temporary app profile.

```powershell
cargo build --release --locked
$scanner = 'C:\path\to\tokscale.exe'

uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python benchmarks/windows_baseline.py `
  --app rust --history --exe target/release/token-monitor-rust.exe --scanner $scanner `
  --scale large --starts 8 --updates 8 --idle-seconds 20 --live-runs 2 `
  --output "$env:TEMP\token-monitor-rust-history-large.json"
```
