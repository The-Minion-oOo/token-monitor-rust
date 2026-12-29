# Roadmap

I want the Rust app to cover the same daily workflows as Token Monitor and work with the existing Android companion. I’ll start on Windows and use the published desktop app to compare responsiveness and resource use with both apps doing the same work.

[Desktop parity checklist](PARITY_CHECKLIST.md) tracks completed features, remaining work, and the results used to verify each milestone.

## Reference versions

- **Desktop.** Use the packaged Windows release v0.108.0 at `ef5387ae6b5f3fb0a00cbf2343cf9f18bdf1d7d4`. Its installer is 136,173,544 bytes. Record installer, portable, and installed sizes separately. [Release and assets](https://github.com/Javis603/token-monitor/releases/tag/v0.108.0) · [Pinned source](https://github.com/Javis603/token-monitor/tree/ef5387ae6b5f3fb0a00cbf2343cf9f18bdf1d7d4)
- **Scanner.** The desktop already runs a Rust Tokscale binary. Both apps now pin the `token-monitor-8ec6738d` fork build on a 4.27.1 base, Javis since v0.112.0. It can collect Today, Month, All Time and daily slices in one windowed scan. The compatibility fallback scans serially. Watch ticks scan Today and apply exact deltas to a valid anchor. The Electron app also shares a renderer across desktop windows and isolates usage work. Those optimizations belong in the baseline. [Scanner manifest](https://github.com/Javis603/token-monitor/blob/v0.113.0/scripts/vendor/tokscale.json) · [Collector and desktop architecture](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/architecture.md)
- **Android.** Use the published v0.108.0 r1 companion and its versioned desktop fixtures for the initial phone compatibility gate. Keep the desktop and Android checkouts independent. [Android release](https://github.com/The-Minion-oOo/token-monitor-android/releases/tag/android-v0.108.0-r1) · [Fixture source](https://github.com/The-Minion-oOo/token-monitor-android/tree/9a2ff95a33d593612f8f0643bc2794db9cc31783/app/src/test/resources/protocol/v0.108.0)

## Architecture

```mermaid
flowchart LR
    Logs[Local usage sources] --> Scanner[Pinned Tokscale and source adapters]
    Scanner --> Accounting[Rust collection and accounting]
    Accounting --> State[Versioned snapshots and history]
    State --> UI[Native tray and desktop views]
    State <--> Sync[Hub client or host]
    Sync <--> Existing[Existing desktop Hubs and agents]
    Sync --> Android[Existing Android companion]
    Accounting --> Agent[Rust headless agent]
    Agent --> Sync
```

**Start with one Rust package.** Keep accounting and snapshot types in library modules, with UI, scanner and OS integration at the edges. Start with a scanner subprocess using the exact release build, flags, calendar, environment and pricing. Add separate packages when the agent or Hub needs a distinct executable or dependency boundary. Consider invoking Tokscale as a library later if traces show significant subprocess, parse or copy cost and equivalent results can be demonstrated.

**Give scan scheduling and publication one owner.** Run bounded scanner work off the UI thread. Coalesce watched source changes, retain a pending change during a scan, and fall back to reconciliation after missed events. Fence work by configuration generation, including source, calendar and pricing changes. Publish immutable snapshots to the UI and Sync. Reuse unchanged parts when profiling shows copies matter. Render expensive views and resolve transcript details on demand. Keep quota polling independent of usage activity and pace it according to provider behavior.

**Try `eframe` and `egui` first.** They support a desktop UI in Rust with event-driven repaint and AccessKit integration. Test a real tray-to-dashboard flow with keyboard focus, Narrator, right-to-left text and IME input, mixed-DPI monitors, a dense scrolling session table, and a small floating overlay. Measure GPU and CPU while visible, occluded and resting in the tray. Evaluate another Rust-native toolkit if those tests expose gaps. Tauri can serve as a WebView comparison if the native prototype raises a specific question. [eframe](https://docs.rs/eframe/latest/eframe/) · [egui accessibility](https://github.com/emilk/egui/blob/main/docs/accessibility.md) · [Tray support](https://github.com/tauri-apps/tray-icon) · [Tauri process model](https://v2.tauri.app/concept/process-model/)

**Separate app state from source data.** Give the experiment its own app identity, profile, cache, device ID and Hub port. Read tool data without modifying it during collection. Keep the benchmark’s scanner caches and source fixtures isolated too. Use versioned settings and recoverable writes. Add SQLite for indexed history or Hub state if the workload needs it. Use OS-backed protection for saved secrets, starting with user-scoped DPAPI on Windows. Later migration should preview a read-only import into the new profile with a clear rollback path. Treat deliberate account switching as a separate, explicitly invoked operation. [Windows DPAPI](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata)

## Delivery order

| Stage | Work | Verification |
| --- | --- | --- |
| 0. Baseline | Version manifest, synthetic Codex and Claude Code data, small and large histories, timestamped actions, and a runner for packaged desktop v0.108.0. | Repeated Electron runs report consistent totals and explainable timing variance. The harness has verified isolation from the daily profile. |
| 1. Windows prototype | A release-mode app that starts in the tray, opens a usage view, collects Today with the pinned scanner, updates after a new turn, and opens a recent session. | The fixture totals match upstream. Compare both apps on the same workload and verify the native UI before choosing the toolkit. |
| 2. Daily-driver core | Full usage ranges, history and retention, session and project detail, search, export, model aliases and pricing, currency, live activity and settings. Start with Codex and Claude Code, then expand by source family. | Checked equality against upstream fixtures across replay, live updates, rollover, restart and manual refresh. Confirm the main Windows workflows on real sources with a separate profile. |
| 3. Sync and limits | Rust Hub client and host modes, standalone Hub and headless agent, subscriptions, shared settings, quota and balance adapters, private pairing and sync settings. Start Hub contract fixtures in stage 0 and run an Android smoke test as soon as a test Hub can serve a real snapshot. | Existing desktop and Android clients work in the matrix below. Provider fixtures prove account isolation, quotas and reset times, stale-data behavior, proxy support, and settings changes. |
| 4. Full desktop parity | Remaining providers and source adapters, Windows WSL and Edge Dock, tray composer and floating bubble, opt-in integrations, macOS menu bar, Notch, WidgetKit and iCloud, Linux tray and window behavior, localization, migration, installers and signed updates. | Verify supported OS-specific flows and publish an explicit parity checklist before calling the rewrite complete. Track plugin API compatibility with the same checklist. |

Keep a feature checklist tied to the pinned release, covering the main window, dashboard, usage and history, quotas, subscriptions, sync modes, platform surfaces and deployment. Capture later upstream features as a separate backlog. Existing Cloudflare Worker deployments remain interoperability targets. Keep native platform bridges narrow where the OS requires them, including WidgetKit. [Desktop features](https://github.com/Javis603/token-monitor/blob/v0.108.0/README.md#features) · [Agent deployment](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/headless-agent.md)

**Test plugin compatibility before committing to a shell.** The existing experimental API gives author JavaScript access to the host renderer DOM and can run an optional Node backend. Exercise one real plugin’s UI and backend as a design spike. Decide from that evidence whether legacy plugins can run in an optional compatibility host or need a new extension API. Any legacy compatibility runtime has a separate performance result and an explicit parity status. [Existing plugin contract](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/plugins/README.md)

## Benchmark design

Run two comparisons. First feed both apps identical accepted snapshots and update frames from the same replay Hub with empty local source roots. The upstream client mode can still collect and upload local data, so confirm scanner and upload activity in the trace. If background collection remains active, report that measurement as stock Hub-client behavior and use a separate instrumented run to isolate UI work. Then run both apps end to end against equivalent copies of the same raw source fixtures and the same verified scanner binary. That measures watching, scanning, cache behavior, aggregation and rendering together. Compare packaged, optimized builds and label any source-instrumented runs separately. Use the upstream Hub scripts for protocol comparisons where applicable. [Upstream mode switching](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/architecture.md#widget-mode-switching) · [Existing Hub benchmark](https://github.com/Javis603/token-monitor/blob/v0.108.0/scripts/benchmark-hub-bandwidth.js)

| Scenario | Primary metrics |
| --- | --- |
| First launch and warm restart | Time from launch to first visible frame, first usable data, and first fresh verified snapshot. Measure each separately. |
| Resting in tray, dashboard open, Edge Dock | CPU-seconds per minute, private bytes and private working set for the complete process tree, wakeups, and GPU activity where available. Compare Edge Dock after equivalent behavior exists. |
| New turns, bursts and manual refresh | Source append or frame delivery to visible update p50 and p95, scan count, child lifetime, peak process-tree memory, CPU time, and file reads/writes. |
| Large session history and a dense view | Time to load, search and open a session, scroll and input latency, and peak memory. Use the same number of rows, filters and live updates. |
| Hub host with subscribers | CPU and peak memory per workload, delivery p50 and p95, bytes per client, and correctness under disconnects and slow readers. Use the same protocol and subscriber mix. |
| Distribution and long-run behavior | Installer and installed size, optional runtime footprint, and memory growth over a workday-length repeat. Test battery impact on suitable hardware before making battery claims. |

- Hold source input, calendar, monitor setup, UI state, update cadence, feature switches, power plan and network conditions constant. Distinguish an empty app cache from a warm restart and a genuinely cold OS run. Use separate benchmark profiles and an isolated Windows account or VM if a stock build cannot be reliably redirected. Use the same kind of environment for both arms.
- Alternate app order, repeat launches and replay windows, and report sample counts and variance alongside medians and tails. Start with 30 launches per arm for each launch mode and enough replay updates to make p95 interpretable. Compare sums at the same timestamp across the app process tree, including renderer, GPU helpers and short-lived scanner children. For short peaks and I/O attribution, use ETW via Windows Performance Recorder. Record an idle machine background sample. [Windows Performance Recorder](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/windows-performance-recorder)
- Agree budgets after capturing the baseline. Initial hypotheses are **30% lower steady-state private bytes** in equivalent views and **20% faster median time to usable data**, with no meaningful regression in active update latency, data accuracy or idle CPU. Preserve the upstream 3–5 second watch expectation for normal ready-state updates. Treat these as targets to test. A run missing required data, features or updates cannot qualify as a parity comparison.

## Correctness and compatibility

**Accounting.** Compare structured snapshots from the same fixture, normalizing only fields such as timestamps and identifiers introduced by the harness. Check exact token buckets, coverage and explicit zeroes, session and device membership, cache and reasoning attribution, pricing and unpriced coverage, and displayed rounding. Include date rollover, DST, duplicate IDs across tools, source replacements, smaller corrected totals, deleted source data, stale caches, archives, restart recovery and canceled scans. Preserve the last good snapshot when a scan fails or returns incomplete data. [Archive behavior](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/archive-replay.md)

**Hub.** Match `/api/health` identity and the protocol’s auth boundaries. Implement the authenticated snapshot routes, account presentation and SSE v4 before expanding to the full producer and administration contract. Exercise full frames, valid deltas and freshness, unknown fields, missing or out-of-order revisions, recovery snapshots, slow clients, and old-Hub fallbacks. Then cover ingest and acknowledgments, subscriptions, device removal, paged ranges and projects, compare-and-set settings, and privacy revocation. Keep runtime and build identity accurate in health. Test auth failures, limits, redaction and secret handling alongside the successful flows. [Wire contract](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/API.md)

| Existing client or service | Compatibility check |
| --- | --- |
| Released Android app → isolated Rust Hub | Pair, load REST data, consume v4 updates, reconnect, retain History and subscriptions, and display shared account labels. Run fixtures and emulator tests first, then check a phone over an existing permitted private route with a test pairing. |
| Rust desktop or agent → reference Node and Worker Hubs | Match acknowledged uploads, aggregate totals and attempted recovery from a rejected base revision. For desktop client mode, verify read paths and settings sync. |
| Existing desktop or agent → Rust Hub | Check ingest, legacy clients, authentication, stale devices, retention, and privacy transitions without changing clients. |

Use a fixture Hub bound to loopback during development. Explicitly configure a separate address and secret for device testing. Keep prompts, responses and raw credentials local. Keep source consent, sharing settings and opt-in routes compatible with the existing product. The daily Android pairing can stay on its current Hub while the experiment runs with a separate test profile.

Run `cargo fmt --check`, Clippy, the fixture and protocol tests, and a debug build for meaningful changes. Use release builds for timings. Review the full diff and repeat relevant checks before a release. Keep upstream attribution and the MIT notice with any source or fixtures reused from the release. [Upstream license](https://github.com/Javis603/token-monitor/blob/v0.108.0/LICENSE)

## Follow the project on GitHub

Track milestones in issues and link the changes and benchmark results from each issue. Include a screenshot, diagram, or chart in issues and pull requests to show the change. Use GitHub Actions for checks and Windows builds, and Releases for installable builds when they are ready. Keep personal logs, credentials and raw traces local. Share synthetic fixtures and scrubbed benchmark summaries on GitHub. [Project issues](https://github.com/The-Minion-oOo/token-monitor-rust/issues)

## First implementation milestone

Pin the baseline and fixtures, record the Electron measurements, then build the Windows tray prototype. Compare Codex and Claude Code totals, open a recent session, and verify the dashboard updates when a scripted new turn finishes. Link the replay, totals and first performance table from the milestone issue.
