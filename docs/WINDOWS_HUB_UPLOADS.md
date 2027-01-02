# Producer uploads to the Windows Hub

An authorized producer can send a JSON snapshot to `POST /api/ingest`. Send `Authorization: Bearer <Hub secret>`, or the secret alone in `x-token-monitor-secret`. Include `x-token-monitor-upload: 1` to receive `upload.version` and an opaque `upload.revision` in the acknowledgment. An older producer can send a full snapshot without the negotiation header.

Send later changes to `POST /api/ingest/delta` with the device ID, the last acknowledged `baseRevision`, and a JSON Patch array. A valid change returns the next revision. A stale, missing, or evicted base receives `409 upload_baseline_mismatch`. Send a current full snapshot to recover. A malformed patch leaves the last accepted snapshot and revision available. [Javis upload contract](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/uploadDelta.js) · [JSON Patch operations](https://www.rfc-editor.org/rfc/rfc6902.html)

The Windows Hub keeps up to 32 producer snapshots in memory with a total 32 MiB serialized budget. A request or reconstructed snapshot can be up to 2 MiB. The Hub starts with session title sharing off and strips titles, previews and message text from the Today, This Month and All Time session records. Replacing the Hub secret invalidates the upload baselines. The built-in local collector keeps its own device ID and usage.

Send `x-token-monitor-response: minimal` for a small acknowledgment. The default acknowledgment includes the current combined stats. The Hub also limits retained producer summaries to 12 MiB, evicting the oldest accepted entries first. [Windows Hub devices](WINDOWS_HUB_DEVICES.md)

## Session title sharing

Start the Windows Hub with `--hub --hub-session-titles` to allow title sharing. A producer can check `GET /api/sync/content`, then enable sharing for its device with `PUT /api/sync/titles/{deviceId}`. Include the returned `generation` as `sessionTitleSyncGeneration` in uploads. The Hub can retain a title of up to 160 characters when the device’s current generation matches. Message text and previews stay private.

Revoking consent, replacing the owner, or removing the device clears retained titles and invalidates the old upload revision. The Hub keeps consent generations across restarts. [Consent replay](../benchmarks/windows_hub_title_privacy.py)

## Paged usage ranges

When the upload acknowledgment includes `fixedRanges: 1`, the producer can send pages for Yesterday, This Week, Last 7 Days and Last 30 Days to `PUT /api/fixed-ranges?deviceId=<deviceId>`. Readers can look up the completed revision in `GET /api/stats` and fetch its pages through `GET /api/fixed-ranges`. An incomplete revision stays hidden. An upload with `x-token-monitor-fixed-ranges: 0` says that its producer shares no sessions, so the Hub deletes the pages it has. A limits-only upload without that header keeps an existing publication for the same observation. Use the Hub’s device removal control to clear pages from an older producer that cannot send the `0` header.

A Hub with a saved profile keeps completed range pages and their device records after restart with the same secret. It saves a completed revision before acknowledging it, and incomplete uploads start again from the first page. If the file with these pages is damaged or comes from another version, the Hub renames it and starts a new one, and the devices send their ranges again. The last report of each device is saved too, in `hub-devices.json`, so after a restart its usage, sessions, history and limits are there before it reports again. A new device is written within half a minute, later reports every five minutes and when the Hub ends. Email addresses, account names, what was spent and whether a session runs are left out of that file. Each publication can use up to 32 MiB, with a 64 MiB budget for completed publications and a separate 32 MiB budget for uploads in progress.

With `dailySessionRanges: 1`, a producer can upload 31 consecutive days through its current day as full pages. Add `daily=1` to read the original daily pages. The standard GET returns the four named windows under the same revision. With `liveSessionTitles: 1`, the Hub adds the titles of these pages to the sessions of today and this month. An upload with `sessionTitlesShared: true` lets it keep the earlier titles until the new pages arrive.

Revoking title consent clears unfinished uploads and retires any named publication that contained titles. Daily usage stays available under a fresh revision with the titles removed. [Fixed-range replay](../benchmarks/windows_hub_fixed_ranges.py)

Windows can read named ranges and share aggregate usage or session counts with either Hub. Windows sends daily pages when the Hub supports them and uses named pages when daily delivery is unavailable. With separate consent on both ends, Windows can include local Codex titles in those pages. [Shared sessions](WINDOWS_DESKTOP_HUB_CLIENT.md#shared-sessions) · [Sharing local usage](WINDOWS_SAVED_HUBS.md#share-local-usage)

## Compact history recovery

After publishing daily pages, a producer can restore a complete history calendar with `POST /api/ingest/compact`. The request uses the current upload baseline and must match the published daily observation. The Hub updates the history calendar and keeps the current usage, session pages, title consent and upload revision. A later upload can reuse the recovered calendar by keeping its revision.

I used the pinned Node uploader with a generated summary large enough to trigger compact recovery. Both Hubs recovered the same 31 dates and retained them on the next delta. The packaged Javis desktop also exported the first local total, a peer update and a later local edit from the Rust Hub. [Node interoperability replay](../benchmarks/windows_node_interop.py)

## Cloudflare Worker Hub

I ran the Javis v0.108.0 Worker locally with a SQLite-backed Durable Object. The Rust desktop sent 350 tokens across a 31-date publication. The Worker also served the four named ranges. The headless agent added another 350 tokens. Windows reconnected after a Worker restart, and the daily manifest and detail pages matched their pre-restart contents. A stale upload baseline returned 409. A full retry added 100 tokens, and removing that producer returned the total to 700.

The Javis Node uploader recovered a 31-date calendar with 203,000 tokens and kept it on the next delta. The Worker also preserved usage totals when a producer revoked session title consent. A missing or wrong secret returned 401 on the configured Worker. With no secret configured, private stats returned 503. [Worker replay](../benchmarks/windows_worker_hub.py) · [Pinned Worker](https://github.com/Javis603/token-monitor/tree/v0.108.0/worker)

### iOS widget requests

I replayed the Scriptable Bearer request and the Widgy compatibility request against the local Worker. Both read 1,600 tokens for Today, 3,800 for This Month, and 10,000 for All Time, with the same costs before and after restart. The public stats route returned 404. The standalone Rust Hub served the same agent usage through Bearer authorization.

Use a Bearer header where the widget supports it and keep the Hub credential out of shared URLs and screenshots. The replay covers HTTP and JSON. iPhone rendering and widget refresh timing remain unverified. [Widget setup](https://github.com/Javis603/token-monitor/blob/v0.108.0/worker/README.md#iphone-via-widgy-or-scriptable) · [Widget replay](../benchmarks/windows_worker_widget.py)

## Windows replay

I ran the pinned Javis v0.108.0 producer against the Rust and Javis Node Hubs on loopback. Both returned the same status sequence. Between the second and third requests, I sent a legacy full snapshot to invalidate the last revision. The local Rust Hub continued to report 350 tokens from its own generated logs.

| Producer request | Body bytes | Rust and Javis response |
| --- | ---: | ---: |
| First full snapshot | 94,083 | 200 |
| Live change | 1,791 | 200 |
| Update with the old revision | 1,758 | 409 |
| Full snapshot retry | 94,050 | 200 |

Both Hubs returned 400 for a failed patch or a changed device ID, 409 for a different device’s revision or the replayed revision, 401 for a wrong secret and 413 for an oversized request. The Rust tests also check credential rotation during an upload, unsuccessful commits, session-text stripping, and an oversized reconstructed snapshot. [Replay script](../benchmarks/windows_hub_uploads.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_hub_uploads_results.json)

## Windows usage regression

I reran the 3,160-log Codex and Claude Code workload on Windows build 26300 with the Hub off. Both raw files record the Rust executable built from `6f4cdd5fb2a8920b41daf993003b2e654128f7d7` and the pinned scanner.

| Measurement | Result | Samples |
| --- | ---: | --- |
| Cold usage ready | 3,429 ms median | 2 starts |
| Warm usage ready | 241 ms median | 2 starts |
| Live usage update | 1,964.5 ms median | 4 edits |
| Dashboard private memory | 140.9 MiB | 5-second interval |
| Hidden private memory | 141.1 MiB | 5-second interval |
| Hidden CPU | 22.1 CPU seconds per minute | 5-second interval, extrapolated |

[Raw Windows benchmark](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_hub_uploads_legacy_rust_results.json) · [Benchmark runner](../benchmarks/windows_baseline.py)
