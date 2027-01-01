# OpenCode, Hermes Agent and Goose on Windows

OpenCode, Hermes Agent and Goose appear in usage, history, model reports, exports and the Hub when the bundled Tokscale scanner finds local records. Session search uses the titles available from OpenCode and Hermes Agent. OpenCode also shows turn counts and the tool names recorded in its database.

- OpenCode follows the scanner’s XDG data directory and reads OpenCode databases and older local messages under `opencode/`. Session details read the current or legacy database. The optional `OPENCODE_DB` path selects a database for details.
- Hermes Agent follows `HERMES_HOME` when set. Otherwise the scanner checks `.hermes` and its documented Windows locations, including profile databases under the active Hermes root.
- Goose follows an absolute `GOOSE_PATH_ROOT` when set. Otherwise it looks for the desktop database in roaming app data and then checks the supported compatibility paths. Goose totals include input and output. Its cache is already included in input.

The usage archive can still read days saved before these sources were added. Limits for these providers have their own steps in the checklist. [Coverage matrix](PROVIDER_COVERAGE.md) · [Goose paths and counts](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/goose.md)

## Windows fixture

The replay uses generated databases and the scanner shipped with both apps. It checks Hub totals and output and cache counts against Javis v0.108.0’s normalizer, then compares OpenCode’s native fields with Javis’s detail reader.

| Source | Today | Prior day | Update checked |
| --- | ---: | ---: | --- |
| OpenCode | 230 | 151 | A new turn moved Today to 266 and refreshed the open session |
| Hermes Agent | 1,650 | 0 | Matching session and model counters counted once |
| Goose | 1,540 | 100 | A write to the open database moved Today to 1,640 |

The OpenCode fixture checks current and legacy schemas, one migrated summary, two sessions in one database, and a metadata-only database ahead of the transcript in search order. The native turn fields match Javis. Javis’s detail reader leaves reasoning out of its turn total for this fixture, while the scanner report counts it separately. Rust includes those reasoning tokens in the displayed turn total when the native fields reconcile with the scanner’s breakdown. [Replay script](../benchmarks/windows_database_sources.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_database_sources_results.json)

The Windows replay used isolated data. It checked a single Rust start to the first Today render (505.1 ms) and one Goose write to the updated Hub response (1,600.8 ms). The OpenCode session updated from 186 to 222 tokens while open.

## Large Windows benchmark

I reran the 3,160-session Codex and Claude Code workload on Windows 11 build 26300 with a Ryzen 7 9800X3D. Both apps used the same scanner executable. Each app completed eight fresh starts, eight starts with existing profiles and two sets of eight live updates. All sixteen live updates in each app matched the fixture.

| Measure per app | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today, median of eight | 4.64 s | 3.52 s |
| Existing profile to Today, median of eight | 1.82 s | 0.23 s |
| New turn to Today, median of sixteen | 2.62 s | 1.94 s |
| Open private memory, median of two | 751 MiB | 140 MiB |
| Hidden private memory, median of two | 626 MiB | 141 MiB |
| Open CPU, both 20-second samples | 0.517 / 0.375 CPU-s/min | 0.000 / 0.000 CPU-s/min |
| Hidden CPU, both 20-second samples | 0.801 / 0.422 CPU-s/min | 4.937 / 6.413 CPU-s/min |

The memory figures include the app and its child processes. The Rust harness also timed when Yesterday, This Month and Last 30 Days were ready. All three ranges were ready in a median 11.15 s on fresh profiles and 0.23 s on existing profiles. The large replay measures the existing Codex and Claude Code workload. The separate database fixture above checks the new sources. [Benchmark script](../benchmarks/windows_baseline.py) · [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_database_sources_large_javis.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_database_sources_large_rust.json)
