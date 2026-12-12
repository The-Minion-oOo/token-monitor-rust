# Desktop parity checklist

**7 of 18 milestones complete · 11 open**

I use Javis’s Token Monitor every day. I’m rebuilding it in Rust, starting with Windows, and using v0.108.0 as the reference for which workflows and platforms to cover. I check off a milestone once its behavior has been tested and the results are linked here. [Reference release](https://github.com/Javis603/token-monitor/releases/tag/v0.108.0) · [Feature list and provider matrix](https://github.com/Javis603/token-monitor/blob/v0.108.0/README.md#features)

## Built and verified

- [x] **1. Benchmark baseline.** Pin Javis’s Windows build and Tokscale. Reuse the same large fixture for usage, startup, live updates, and resource measurements. [Baseline and replay](WINDOWS_BASELINE.md)
- [x] **2. Native Windows tray and live Today view.** Open, hide, refresh, and quit from the tray. Collect Codex and Claude Code usage and open a recent session. [Tray prototype](WINDOWS_PROTOTYPE.md)
- [x] **3. Basic Windows history and ranges.** Add Yesterday, This Month, and Last 30 Days, with daily charts and retained counts after logs disappear. [Windows history](WINDOWS_HISTORY.md)
- [x] **4. Portable builds and model cost.** Ship Windows ZIPs with Tokscale. Verify history across upgrades and estimate cost by model in Today, This Month, and All Time. [Model comparison](WINDOWS_PERIOD_MODELS.md) · [Portable builds](WINDOWS_PORTABLE.md)
- [x] **5. Basic Windows Hub and Android pairing.** Pair from Settings, save the secret, recover live updates after restart, and revoke old clients when the secret changes. Emulator verification is complete. The physical-phone test is tracked in step 13. [Preview 4](https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag/v0.1.0-preview.4)
- [x] **6. Local session search.** Search available Codex and Claude Code sessions by project, model, ID, and date. Open the model and token breakdown and verify older sessions and live updates. [Search and replay](WINDOWS_SESSIONS.md)

## Windows daily driver

- [x] **7. Main dashboard, sessions, and projects.** Windows has a configurable Home, daily trends by tool and model, fixed weekly and rolling ranges, local project views, a 370-day activity calendar with streaks, searchable session titles, per-turn token counts, and an optional live token rate. [Windows Home](WINDOWS_HOME.md) · [Windows model trends](WINDOWS_MODEL_TRENDS.md) · [Windows dashboard and projects](WINDOWS_DASHBOARD.md) · [Windows activity calendar](WINDOWS_ACTIVITY.md) · [Windows session details](WINDOWS_SESSION_DETAILS.md) · [Live token rate](WINDOWS_LIVE_RATE.md)
- [ ] **8. Collection, pricing, and export settings.** Windows has model display names and custom Codex and Claude Code rates, with the revised estimates shared through the Android Hub. Currency and exchange rates, extra source folders, cadence and retention controls, and CSV and JSON exports are still open. [Windows model pricing](WINDOWS_MODEL_PRICING.md)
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

## Testing a preview

If a workflow behaves differently in the Rust preview, open an issue with the preview version, operating system, and steps to reproduce it. The links above point to the checks and benchmarks for work already shipped. [Windows preview](WINDOWS_PORTABLE.md) · [Project issues](https://github.com/The-Minion-oOo/token-monitor-rust/issues)
