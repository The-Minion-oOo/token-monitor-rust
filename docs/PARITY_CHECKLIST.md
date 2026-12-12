# Desktop parity checklist

**6 of 18 milestones complete · 12 open**

I’m using Javis’s v0.108.0 release as the finish line for this rewrite. For a milestone to count, the Rust app needs to cover the same workflows, reporting, and compatibility on the platforms that release supports. Each milestone can take several PRs. The milestone gets checked after its verification is linked. [Reference release](https://github.com/Javis603/token-monitor/releases/tag/v0.108.0) · [Feature list and provider matrix](https://github.com/Javis603/token-monitor/blob/v0.108.0/README.md#features)

## Built and verified

- [x] **1. Benchmark baseline.** Pin Javis’s Windows build and Tokscale. Reuse the same large fixture for usage, startup, live updates, and resource measurements. [Baseline and replay](WINDOWS_BASELINE.md)
- [x] **2. Native Windows tray and live Today view.** Open, hide, refresh, and quit from the tray. Collect Codex and Claude Code usage and open a recent session. [Tray prototype](WINDOWS_PROTOTYPE.md)
- [x] **3. Basic Windows history and ranges.** Add Yesterday, This Month, and Last 30 Days, with daily charts and retained counts after logs disappear. [Windows history](WINDOWS_HISTORY.md)
- [x] **4. Portable builds and model cost.** Ship Windows ZIPs with Tokscale. Verify history across upgrades and estimate cost by model in Today, This Month, and All Time. [Model comparison](WINDOWS_PERIOD_MODELS.md) · [Portable builds](WINDOWS_PORTABLE.md)
- [x] **5. Basic Windows Hub and Android pairing.** Pair from Settings, save the secret, recover live updates after restart, and revoke old clients when the secret changes. Emulator verification is complete. The physical-phone test is tracked in step 13. [Preview 4](https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag/v0.1.0-preview.4)
- [x] **6. Local session search.** Search available Codex and Claude Code sessions by project, model, ID, and date. Open the model and token breakdown and verify older sessions and live updates. [Search and replay](WINDOWS_SESSIONS.md)

## Windows daily driver

- [ ] **7. Main dashboard, sessions, and projects.** Add configurable Home, a dedicated dashboard, project views, heatmap, streaks, per-tool and per-model trends, live token rate, and the rest of the fixed ranges. Extend session detail to titles and per-turn token breakdowns from local transcripts. Check displayed totals against the same logs in Javis.
- [ ] **8. Collection, pricing, and export settings.** Add model aliases, custom prices, currency and exchange rates, extra source folders, cadence and retention controls, and matching CSV and JSON exports, including scheduled exports. Verify restarts, deleted logs, and migration of the saved history format.
- [ ] **9. Windows desktop surfaces.** Add Edge Dock, floating bubble, richer tray readouts, layout customization, appearance settings, tool ordering, global shortcuts, and launch at sign-in. Check keyboard and screen-reader use, mixed DPI, multiple monitors, and fullscreen behavior.
- [ ] **10. Limits and subscriptions for the first two tools.** Add Codex and Claude limits, reset windows, account and quota history, explicit Codex account switching, subscription renewals and top-ups, and supported proxy handling. Verify account isolation and work through the flow with test accounts.

## Full desktop coverage

- [ ] **11. Remaining tool and provider matrix.** Cover each reference-release source and quota adapter, including local files, databases, supported account exports, and WSL. Check usage, limits, or session details for each tool against what Javis supports, with platform and account dependencies recorded.
- [ ] **12. Multi-device desktop sync.** Add Rust desktop client mode and complete host mode for uploads, multiple devices, history and project requests, saved Hubs, shared settings and account labels, and privacy controls. Verify both directions against existing apps and Hubs.
- [ ] **13. Standalone Hub, agent, and mobile interoperability.** Build the Rust headless pieces for servers and WSL. Test desktop and agent workflows against the Node and Cloudflare Hub protocols, the Worker-backed iOS widget route, and the released Android app on a physical phone.
- [ ] **14. macOS desktop.** Bring the shared app to Apple silicon and Intel with native app and menu-bar behavior, Notch Panel, Edge Dock, floating surfaces, global shortcuts, and accessibility. Check actual machines where platform behavior differs.
- [ ] **15. Linux desktop.** Port window and tray behavior, autostart, settings and credential storage, and the AppImage workflow. Verify supported tray and window flows on the target desktop environments.
- [ ] **16. Platform and opt-in integrations.** Add WidgetKit and iCloud sync on macOS, and match the supported status and Discord integrations with their opt-in controls. Verify the behavior in each supported environment.
- [ ] **17. Existing plugins.** Test representative Javis plugins with both UI and a backend. Decide how to keep legacy compatibility in the native app, then verify placement, configuration, and lifecycle. Record any plugin classes that still need support.
- [ ] **18. Migration and release acceptance.** Verify installation, signing, upgrades and rollback, localization, and import from the existing app. Run the parity matrix and the final Windows, macOS, and Linux performance checks on comparable builds.

## Check-ins and timing

Routine issues, benchmarks, and PRs can be batched by milestone. I’d plan for **about five check-ins** that need your input.

| Check-in | What I’ll need from you |
| --- | --- |
| Windows daily use | Try the dashboard, exports, and desktop controls with your normal workflow. |
| Accounts and phone | Use separate test accounts where needed and run the physical Android pairing test. The phone test can happen as soon as the device is available. |
| macOS and Linux | Confirm which real machines or runners are available for platform checks. |
| Plugins and distribution | Decide what legacy plugin runtime is acceptable and arrange signing access if needed. |
| Final acceptance | Review the remaining parity gaps and try migration before the stable release. |

At a steady development cadence, I’d budget **roughly 4–8 active development weeks for the Windows daily-driver milestones** and **3–6+ months for the full checklist**. These are planning estimates. Provider access, hardware testing, plugin compatibility, and signing can extend the timeline. I’ll revise the estimate after the Windows daily-driver check.
