# Producer uploads to the Windows Hub

An authorized producer can send a JSON snapshot to `POST /api/ingest`. Send `Authorization: Bearer <Hub secret>`. Include `x-token-monitor-upload: 1` to receive `upload.version` and an opaque `upload.revision` in the acknowledgment. An older producer can send a full snapshot without the negotiation header.

Send later changes to `POST /api/ingest/delta` with the device ID, the last acknowledged `baseRevision`, and a JSON Patch array. A valid change returns the next revision. A stale, missing, or evicted base receives `409 upload_baseline_mismatch`. Send a current full snapshot to recover. A malformed patch leaves the last accepted snapshot and revision available. [Javis upload contract](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/uploadDelta.js) · [JSON Patch operations](https://www.rfc-editor.org/rfc/rfc6902.html)

The Windows Hub keeps up to 32 producer snapshots in memory with a total 32 MiB serialized budget. A request or reconstructed snapshot can be up to 2 MiB. The Hub strips titles, previews and message text fields from the Today, This Month and All Time session records before storing a snapshot. Replacing the Hub secret invalidates the upload baselines. The built-in local collector keeps its own device ID and usage.

This checkpoint returns the minimal acknowledgment that the Javis producer uses. Javis can also return aggregated stats with its default acknowledgment. Device views, aggregation and history requests have separate checklist steps. [Multi-device checklist](PARITY_CHECKLIST.md#12-multi-device-desktop-sync)

## Windows replay

I ran the pinned Javis v0.108.0 producer against the Rust and Javis Node Hubs on loopback. Both returned the same status sequence. Between the second and third requests, I sent a legacy full snapshot to invalidate the last revision. The local Rust Hub continued to report 350 tokens from its own generated logs.

| Producer request | Body bytes | Rust and Javis response |
| --- | ---: | ---: |
| First full snapshot | 94,083 | 200 |
| Live change | 1,791 | 200 |
| Update with the old revision | 1,758 | 409 |
| Full snapshot retry | 94,050 | 200 |

Both Hubs returned 400 for a failed patch or a changed device ID, 409 for a different device’s revision or the replayed revision, 401 for a wrong secret and 413 for an oversized request. The Rust tests also check credential rotation during an upload, unsuccessful commits, session-text stripping, and an oversized reconstructed snapshot. [Replay script](../benchmarks/windows_hub_uploads.py) · [Raw results](../benchmarks/windows_hub_uploads_results.json)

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

[Raw Windows benchmark](../benchmarks/windows_hub_uploads_legacy_rust_results.json) · [Benchmark runner](../benchmarks/windows_baseline.py)
