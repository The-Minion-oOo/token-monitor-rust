# Desktop parity checklist

**11 of 18 milestones complete · 78 of 90 development steps verified**

**Desktop Preview 5 includes the development comparisons.** [Release notes](https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag/v0.1.0-preview.5) · [Desktop parity matrix](DESKTOP_PARITY.md)

I use Javis’s Token Monitor every day. I’m rebuilding it in Rust, starting with Windows, and using v0.108.0 as the reference for which workflows and platforms to cover. [Reference release](https://github.com/Javis603/token-monitor/releases/tag/v0.108.0) · [Feature list and provider matrix](https://github.com/Javis603/token-monitor/blob/v0.108.0/README.md#features)

An unchecked step still has work or testing left. The issue tracks what remains, and the linked PR shows what has merged and how I tested it. I check off a step when the listed work has passed. A milestone is complete when all its steps are checked. [Project issues](https://github.com/The-Minion-oOo/token-monitor-rust/issues)

Before starting each step, I scan the Rust codebase built so far for duplicated logic and check whether the new feature can reuse existing code. I simplify code where it makes the app easier to maintain and verify that existing behavior, visuals, and performance hold up. If a larger cleanup deserves its own review, I track it separately.

Each PR records what changed and how I checked it. For benchmark runs I put the measurements, test setup, and sample counts in the PR description. I keep new raw runs and local logs on the test machine. The Results links lead to published summaries and earlier generated test data.

[Built and verified](#built-and-verified) · [Windows daily driver](#windows-daily-driver) · [Full desktop coverage](#full-desktop-coverage)

## Built and verified

### 1. Benchmark baseline

- [x] **1.1 Windows benchmark baseline.** Pin Javis and Tokscale and record startup, live updates, and resource use on an isolated fixture. [Issue #1](https://github.com/The-Minion-oOo/token-monitor-rust/issues/1) · [Commit](https://github.com/The-Minion-oOo/token-monitor-rust/commit/4d20edb26360ddb923a58e4b2eb760de57688d1d) · [Results](WINDOWS_BASELINE.md)

### 2. Native Windows tray and live Today view

- [x] **2.1 Tray prototype.** Open, hide, refresh, and quit from the tray. Show live Today counts and recent sessions for Codex and Claude Code. [Issue #2](https://github.com/The-Minion-oOo/token-monitor-rust/issues/2) · [Commit](https://github.com/The-Minion-oOo/token-monitor-rust/commit/4701ce3f3f0e6625df5d137af6d534c0462842e0) · [Results](WINDOWS_PROTOTYPE.md)

### 3. Basic Windows history and ranges

- [x] **3.1 History and date ranges.** Add Yesterday, This Month, and Last 30 Days with daily charts. Verify retained counts after source logs disappear. [Issue #3](https://github.com/The-Minion-oOo/token-monitor-rust/issues/3) · [PR #4](https://github.com/The-Minion-oOo/token-monitor-rust/pull/4) · [Results](WINDOWS_HISTORY.md)

### 4. Portable builds and model cost

- [x] **4.1 Portable Windows ZIP.** Bundle the pinned Tokscale executable and verify the extracted preview. [Issue #9](https://github.com/The-Minion-oOo/token-monitor-rust/issues/9) · [PR #10](https://github.com/The-Minion-oOo/token-monitor-rust/pull/10) · [Results](WINDOWS_PORTABLE.md)
- [x] **4.2 All Time usage and cost.** Show totals and estimated costs in Windows and through the Android Hub. [Issue #11](https://github.com/The-Minion-oOo/token-monitor-rust/issues/11) · [PR #12](https://github.com/The-Minion-oOo/token-monitor-rust/pull/12) · [Results](WINDOWS_ALL_TIME.md)
- [x] **4.3 Preview 2 upgrade.** Verify that history carries over from preview 1 and check Android sync with a separate pairing. [Issue #13](https://github.com/The-Minion-oOo/token-monitor-rust/issues/13) · [PR #14](https://github.com/The-Minion-oOo/token-monitor-rust/pull/14) · [Results](WINDOWS_PREVIEW_2.md)
- [x] **4.4 Usage and cost by model.** Add the model breakdown for Codex and Claude Code in Windows and through the Hub. [Issue #15](https://github.com/The-Minion-oOo/token-monitor-rust/issues/15) · [PR #16](https://github.com/The-Minion-oOo/token-monitor-rust/pull/16) · [Results](WINDOWS_MODEL_USAGE.md)
- [x] **4.5 Today and This Month model breakdowns.** Check the same model costs in short ranges and verify month rollover. [Issue #17](https://github.com/The-Minion-oOo/token-monitor-rust/issues/17) · [PR #18](https://github.com/The-Minion-oOo/token-monitor-rust/pull/18) · [Results](WINDOWS_PERIOD_MODELS.md)

### 5. Basic Windows Hub and Android pairing

- [x] **5.1 First Hub snapshot.** Serve authenticated Windows usage to the existing Android companion. [Issue #5](https://github.com/The-Minion-oOo/token-monitor-rust/issues/5) · [PR #6](https://github.com/The-Minion-oOo/token-monitor-rust/pull/6) · [Android Hub](ANDROID_HUB.md)
- [x] **5.2 Live Android reconnect.** Recover live updates after disconnect and verify a display refresh after reconnect. [Issue #7](https://github.com/The-Minion-oOo/token-monitor-rust/issues/7) · [PR #8](https://github.com/The-Minion-oOo/token-monitor-rust/pull/8) · [Results](WINDOWS_HUB_BENCHMARK.md)
- [x] **5.3 Pair from Windows Settings.** Save the pairing secret, test rotation and recovery in the emulator, and publish preview 4. The physical-phone check is tracked in 13.6. [Issue #19](https://github.com/The-Minion-oOo/token-monitor-rust/issues/19) · [PR #20](https://github.com/The-Minion-oOo/token-monitor-rust/pull/20) · [Results](WINDOWS_PREVIEW_4.md) · [Preview 4](https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag/v0.1.0-preview.4)

### 6. Local session search

- [x] **6.1 Search session history.** Find sessions by project, model, ID, or date and open their usage breakdown. Verify archived sessions and live updates. [Issue #21](https://github.com/The-Minion-oOo/token-monitor-rust/issues/21) · [PR #22](https://github.com/The-Minion-oOo/token-monitor-rust/pull/22) · [Results](WINDOWS_SESSIONS.md)

### 7. Main dashboard, sessions, and projects

- [x] **7.1 Windows dashboard and projects.** Add daily trends by tool and searchable local project totals. [Issue #23](https://github.com/The-Minion-oOo/token-monitor-rust/issues/23) · [PR #24](https://github.com/The-Minion-oOo/token-monitor-rust/pull/24) · [Results](WINDOWS_DASHBOARD.md)
- [x] **7.2 Activity calendar and streaks.** Add the 370-day calendar and verify that it uses retained history. [Issue #25](https://github.com/The-Minion-oOo/token-monitor-rust/issues/25) · [PR #26](https://github.com/The-Minion-oOo/token-monitor-rust/pull/26) · [Results](WINDOWS_ACTIVITY.md)
- [x] **7.3 Configurable Home.** Save the default range and choose which sections to show. [Issue #28](https://github.com/The-Minion-oOo/token-monitor-rust/issues/28) · [PR #29](https://github.com/The-Minion-oOo/token-monitor-rust/pull/29) · [Results](WINDOWS_HOME.md)
- [x] **7.4 Trends by model and weekly ranges.** Add This Week and Last 7 Days and verify week rollover. [Issue #30](https://github.com/The-Minion-oOo/token-monitor-rust/issues/30) · [PR #31](https://github.com/The-Minion-oOo/token-monitor-rust/pull/31) · [Results](WINDOWS_MODEL_TRENDS.md)
- [x] **7.5 Session titles and turn details.** Search saved titles and open per-turn token counts from local transcripts. [Issue #32](https://github.com/The-Minion-oOo/token-monitor-rust/issues/32) · [PR #33](https://github.com/The-Minion-oOo/token-monitor-rust/pull/33) · [Results](WINDOWS_SESSION_DETAILS.md)
- [x] **7.6 Live token rate.** Add the optional Home readout and check timed usage, idle, and restart. [Issue #34](https://github.com/The-Minion-oOo/token-monitor-rust/issues/34) · [PR #35](https://github.com/The-Minion-oOo/token-monitor-rust/pull/35) · [Results](WINDOWS_LIVE_RATE.md)

## Windows daily driver

### 8. Collection, pricing, and export settings

- [x] **8.1 Model aliases and custom prices.** Save Windows display names and token rates and verify the updated costs through the Android Hub. [Issue #36](https://github.com/The-Minion-oOo/token-monitor-rust/issues/36) · [PR #37](https://github.com/The-Minion-oOo/token-monitor-rust/pull/37) · [Results](WINDOWS_MODEL_PRICING.md)
- [x] **8.2 Display currency and exchange rates.** Choose a display currency and use a downloaded or manual rate. Check restart and rounding against Javis and verify USD costs through the Android Hub. [Issue #40](https://github.com/The-Minion-oOo/token-monitor-rust/issues/40) · [PR #41](https://github.com/The-Minion-oOo/token-monitor-rust/pull/41) · [Results](WINDOWS_DISPLAY_CURRENCY.md)
- [x] **8.3 Collection and retention settings.** Add custom source folders, collection frequency, and a local archive switch. Verify overlapping folders, a settings change while running, and deleted logs. [Issue #42](https://github.com/The-Minion-oOo/token-monitor-rust/issues/42) · [PR #43](https://github.com/The-Minion-oOo/token-monitor-rust/pull/43) · [Results](WINDOWS_COLLECTION.md)
- [x] **8.4 Manual CSV and JSON exports.** Save the selected range and check the counts and USD costs against Windows and Javis. Verify retained usage and a failed write. [Issue #44](https://github.com/The-Minion-oOo/token-monitor-rust/issues/44) · [PR #45](https://github.com/The-Minion-oOo/token-monitor-rust/pull/45) · [Results](WINDOWS_MANUAL_EXPORTS.md)
- [x] **8.5 Scheduled exports.** Save a folder, range, and interval. Verify unchanged files, restart, and retries after a failed write. [Issue #46](https://github.com/The-Minion-oOo/token-monitor-rust/issues/46) · [PR #47](https://github.com/The-Minion-oOo/token-monitor-rust/pull/47) · [Results](WINDOWS_SCHEDULED_EXPORTS.md)

### 9. Windows desktop surfaces

- [x] **9.1 Tray readouts and layout.** Choose the usage range and combined or per-tool views. Show tokens, estimated cost, and recent local Codex quota in the Windows tray. [Issue #48](https://github.com/The-Minion-oOo/token-monitor-rust/issues/48) · [PR #49](https://github.com/The-Minion-oOo/token-monitor-rust/pull/49) · [Results](WINDOWS_TRAY_READOUTS.md)
- [x] **9.2 Appearance and tool order.** Choose Dark, Light, or Follow Windows and adjust text size. Save which tool rows appear in Home and Dashboard summaries and in what order. [Issue #50](https://github.com/The-Minion-oOo/token-monitor-rust/issues/50) · [PR #51](https://github.com/The-Minion-oOo/token-monitor-rust/pull/51) · [Results](WINDOWS_APPEARANCE.md)
- [x] **9.3 Edge Dock.** Check left and right edges, auto-hide, and usage, session, and local quota cards on one and two displays. [Issue #52](https://github.com/The-Minion-oOo/token-monitor-rust/issues/52) · [PR #53](https://github.com/The-Minion-oOo/token-monitor-rust/pull/53) · [Results](WINDOWS_EDGE_DOCK.md)
- [x] **9.4 Floating bubble.** Drag a saved shortcut to Home, show Today's tokens, and hide it during fullscreen on either display. [Issue #54](https://github.com/The-Minion-oOo/token-monitor-rust/issues/54) · [PR #55](https://github.com/The-Minion-oOo/token-monitor-rust/pull/55) · [Results](WINDOWS_FLOATING_BUBBLE.md)
- [x] **9.5 Global shortcuts and launch at sign-in.** Show or hide the Windows app with a saved shortcut, handle conflicts, and register the tray startup command. [Issue #56](https://github.com/The-Minion-oOo/token-monitor-rust/issues/56) · [PR #57](https://github.com/The-Minion-oOo/token-monitor-rust/pull/57) · [Results](WINDOWS_SHORTCUTS.md)
- [x] **9.6 Windows desktop acceptance.** Check keyboard and screen-reader use, mixed DPI, multiple monitors, and fullscreen across the new surfaces. [Issue #58](https://github.com/The-Minion-oOo/token-monitor-rust/issues/58) · [PR #59](https://github.com/The-Minion-oOo/token-monitor-rust/pull/59) · [Results](WINDOWS_DESKTOP_ACCEPTANCE.md)

### Windows visual parity (open)

I reopened visual parity after comparing the two builds with the same generated logs, date range, theme, window size, and scaling. Each completed step links to the matched window captures. [Matched Windows captures](WINDOWS_MATCHED_PARITY.md)

- [x] **V1 Home header and navigation.** Move Day, Month, and Total into the top row. Align the headline and footer and check the date controls at the minimum window size. [Issue #70](https://github.com/The-Minion-oOo/token-monitor-rust/issues/70) · [PR #71](https://github.com/The-Minion-oOo/token-monitor-rust/pull/71) · [Results](WINDOWS_MATCHED_PARITY.md#home-header-and-navigation)
- [x] **V2 Home limits panel.** Compare the empty panel and aligned quota rows against the same generated quota windows. Check compact size, reset timing, and stale local data. [Issue #218](https://github.com/The-Minion-oOo/token-monitor-rust/issues/218) · [PR #219](https://github.com/The-Minion-oOo/token-monitor-rust/pull/219) · [Results](WINDOWS_MATCHED_PARITY.md#home-limits-panel)
- [x] **V3 Home model and session rows.** Compare model shares, aliases, and current and recent Codex and Claude Code sessions. Check navigation into Models and the exact session detail. [Issue #221](https://github.com/The-Minion-oOo/token-monitor-rust/issues/221) · [PR #222](https://github.com/The-Minion-oOo/token-monitor-rust/pull/222) · [Results](WINDOWS_MATCHED_PARITY.md#home-model-and-session-rows)
- [x] **V4 Home activity and trend.** Match heatmap order, spacing, month labels, and the compact daily line while checking the same retained days. [Issue #223](https://github.com/The-Minion-oOo/token-monitor-rust/issues/223) · [PR #224](https://github.com/The-Minion-oOo/token-monitor-rust/pull/224) · [Results](WINDOWS_MATCHED_PARITY.md#home-activity-and-trend)
- [ ] **V5 Dashboard Overview.**
  - [x] Open Overview from Home and the tray. Compare totals, token categories, live velocity, and workspace-to-session navigation. [Issue #225](https://github.com/The-Minion-oOo/token-monitor-rust/issues/225) · [PR #226](https://github.com/The-Minion-oOo/token-monitor-rust/pull/226) · [Results](WINDOWS_MATCHED_PARITY.md#dashboard-overview)
  - [ ] Compare the separate Dashboard window, message and active-time totals, extra summary panels, and alternate topology views.
- [x] **V6 Dashboard Trends.**
  - [x] Compare token bars and K-line, independent tool and model filters, retained tool ranges, and the daily ledger. [Issue #227](https://github.com/The-Minion-oOo/token-monitor-rust/issues/227) · [PR #228](https://github.com/The-Minion-oOo/token-monitor-rust/pull/228) · [Results](WINDOWS_MATCHED_PARITY.md#dashboard-trends-token-charts)
  - [x] Compare daily costs and check the tool and model controls. Verify missing costs after source logs are removed. [Issue #230](https://github.com/The-Minion-oOo/token-monitor-rust/issues/230) · [PR #231](https://github.com/The-Minion-oOo/token-monitor-rust/pull/231) · [Results](WINDOWS_MATCHED_PARITY.md#dashboard-trends-daily-cost)
  - [x] Compare 90 days, 365 days, and All with the same model data. Check the 370-day cap and the retained chart after log removal. [Issue #234](https://github.com/The-Minion-oOo/token-monitor-rust/issues/234) · [PR #235](https://github.com/The-Minion-oOo/token-monitor-rust/pull/235) · [Results](WINDOWS_MATCHED_PARITY.md#dashboard-trends-extended-history)
- [ ] **V7 Projects and Activity navigation.**
  - [x] Compare local Projects as a main view, including date changes, empty and filtered lists, Settings return, and the day opened from Home. [Issue #232](https://github.com/The-Minion-oOo/token-monitor-rust/issues/232) · [PR #233](https://github.com/The-Minion-oOo/token-monitor-rust/pull/233) · [Results](WINDOWS_MATCHED_PARITY.md#projects-and-activity-navigation)
  - [ ] Compare per-project cost and project grouping across devices.
- [ ] **V8 Sessions list and search.**
  - [x] Compare local date controls, sorting, tool filters, title search, and Settings return. [Issue #237](https://github.com/The-Minion-oOo/token-monitor-rust/issues/237) · [PR #238](https://github.com/The-Minion-oOo/token-monitor-rust/pull/238) · [Results](WINDOWS_MATCHED_PARITY.md#sessions-list-and-search)
  - [x] Compare retained session rows and date totals after source logs are removed. [Issue #239](https://github.com/The-Minion-oOo/token-monitor-rust/issues/239) · [PR #240](https://github.com/The-Minion-oOo/token-monitor-rust/pull/240) · [Results](WINDOWS_MATCHED_PARITY.md#retained-sessions-after-source-logs-are-removed)
  - [x] Show the saved title for retained Codex sessions when one local Codex source still has the name. [Issue #241](https://github.com/The-Minion-oOo/token-monitor-rust/issues/241) · [PR #242](https://github.com/The-Minion-oOo/token-monitor-rust/pull/242) · [Results](WINDOWS_MATCHED_PARITY.md#saved-codex-titles-in-retained-sessions)
  - [ ] Compare recorded call counts, cache share, and live activity in the session rows.
- [ ] **V9 Session detail.** Match prompt groups, reply rows, token categories, and estimates. Trace any cost difference back to the recorded rates and token accounting.
  - [x] Compare Claude Code prompt groups, duplicate replies, recorded token categories, and cost at compact and wide sizes. [Issue #243](https://github.com/The-Minion-oOo/token-monitor-rust/issues/243) · [PR #244](https://github.com/The-Minion-oOo/token-monitor-rust/pull/244) · [Results](WINDOWS_MATCHED_PARITY.md#session-prompt-groups)
  - [x] Compare date-scoped replies across midnight and month rollover, and keep multiple prompt groups open during new replies. [Issue #249](https://github.com/The-Minion-oOo/token-monitor-rust/issues/249) · [PR #250](https://github.com/The-Minion-oOo/token-monitor-rust/pull/250) · [Results](WINDOWS_MATCHED_PARITY.md#session-detail-date-ranges)
  - [ ] Finish the detail layout and compare reply prices and row spacing in both themes at compact and wide sizes.
- [ ] **V10 Settings and Appearance.** Compare each shared section and verify theme, text size, layout changes, and return navigation.
  - [x] Compare section order, the compact usage footer, accordion navigation, keyboard focus, and return to Home. [Issue #245](https://github.com/The-Minion-oOo/token-monitor-rust/issues/245) · [PR #246](https://github.com/The-Minion-oOo/token-monitor-rust/pull/246) · [Results](WINDOWS_MATCHED_PARITY.md#windows-settings-sections)
  - [ ] Compare expanded General, Main, and Window controls.
  - [ ] Compare Appearance themes, text sizes, and window scaling.
  - [ ] Compare expanded Collection, AI Tool Limits, Subscriptions, Multi-device Sync, and Plugins controls.
- [ ] **V11 Codex Limits view.** Compare available, signed-out, and stale states at the same range and window size.
  - [x] Compare current, expired, and signed-out readings, generated credits and quotas, and Settings return. [Issue #247](https://github.com/The-Minion-oOo/token-monitor-rust/issues/247) · [PR #248](https://github.com/The-Minion-oOo/token-monitor-rust/pull/248) · [Results](WINDOWS_MATCHED_PARITY.md#windows-codex-limits-states)
  - [ ] Compare account controls and finish the remaining reset and credit presentation differences.
- [ ] **V12 Windows tray.** Compare the tray icon, tooltip, and menu using the same usage, preferences, and Windows taskbar placement.
  - [x] Compare generated readouts and verify the seven native Open View commands. [Issue #251](https://github.com/The-Minion-oOo/token-monitor-rust/issues/251) · [PR #252](https://github.com/The-Minion-oOo/token-monitor-rust/pull/252) · [Results](WINDOWS_TRAY_READOUTS.md#open-view-and-readout-rows)
  - [x] Compare the Tray Display presets, native selection state, saved layouts, and the Custom route. [Issue #253](https://github.com/The-Minion-oOo/token-monitor-rust/issues/253) · [PR #254](https://github.com/The-Minion-oOo/token-monitor-rust/pull/254) · [Results](WINDOWS_TRAY_READOUTS.md#tray-display-presets)
  - [ ] Compare the remaining display and window controls, then verify native taskbar placement, hover, and keyboard delivery.
- [ ] **V13 Edge Dock.** Compare layout and reveal behavior at the same display edges, then check two monitors with mixed DPI.
  - [x] Match the 64 DIP rail and default placement, then compare both edges and run two extended display placement cases. [Issue #259](https://github.com/The-Minion-oOo/token-monitor-rust/issues/259) · [PR #260](https://github.com/The-Minion-oOo/token-monitor-rust/pull/260) · [Results](WINDOWS_EDGE_DOCK.md#rail-placement)
  - [ ] Compare the reveal timing, card controls, and direct pointer movement on matching displays.
- [ ] **V14 Floating bubble.** Compare size, indicators, shortcuts, and fullscreen behavior at matching display bounds.
- [ ] **V15 Tools view.** Compare the reference’s standalone tools list using Codex and Claude Code, then wire it into the Windows view switcher.
- [ ] **V16 Models view.** Compare the standalone model list, usage shares, and range controls using the same model aliases and totals.
- [ ] **V17 Windows visual acceptance.** Repeat the shared view captures in Light and Dark at compact and wide sizes, check keyboard navigation, and record any remaining differences.

The Devices and Subscriptions views and plugin panels are tracked under [multi-device sync](#12-multi-device-desktop-sync), [limits and subscriptions](#10-limits-and-subscriptions-for-the-first-two-tools), and [plugins](#17-existing-plugins).

#### Earlier Windows comparisons

- [x] **Home and Dashboard.** Check navigation, density, date filters, themes, charts, projects, and activity on the same generated usage. [Issue #62](https://github.com/The-Minion-oOo/token-monitor-rust/issues/62) · [PR #63](https://github.com/The-Minion-oOo/token-monitor-rust/pull/63) · [Results](WINDOWS_VISUAL_PASS.md)
- [x] **Sessions.** Match the list and single-session layout, date controls, tool filters, and reply rows. [Issue #64](https://github.com/The-Minion-oOo/token-monitor-rust/issues/64) · [PR #65](https://github.com/The-Minion-oOo/token-monitor-rust/pull/65) · [Results](WINDOWS_SESSIONS_VISUAL.md)
- [x] **Settings and Limits.** Match the Settings section list and Codex quota meters in both themes. [Issue #66](https://github.com/The-Minion-oOo/token-monitor-rust/issues/66) · [PR #67](https://github.com/The-Minion-oOo/token-monitor-rust/pull/67) · [Results](WINDOWS_SETTINGS_LIMITS_VISUAL.md)
- [x] **Windows comparison before reopening.** Review the Windows frame, Home limits and activity, the Dashboard overview, and prompt-grouped replies. [Issue #68](https://github.com/The-Minion-oOo/token-monitor-rust/issues/68) · [PR #69](https://github.com/The-Minion-oOo/token-monitor-rust/pull/69) · [Results](WINDOWS_FINAL_VISUAL.md)

Javis’s interactive workspace flow and wider provider coverage remain ahead. Per-reply cost is available where the local records and saved rates support it.

### 10. Limits and subscriptions for the first two tools

- [x] **10.1 Codex limits.** Show quota windows, remaining usage, and reset times with stale-data handling. [Issue #60](https://github.com/The-Minion-oOo/token-monitor-rust/issues/60) · [PR #61](https://github.com/The-Minion-oOo/token-monitor-rust/pull/61) · [Results](WINDOWS_CODEX_LIMITS.md)
- [x] **10.2 Claude Code limits.** Show the five-hour and weekly windows, remaining usage, and reset times from the Claude Code status line. [Issue #72](https://github.com/The-Minion-oOo/token-monitor-rust/issues/72) · [PR #73](https://github.com/The-Minion-oOo/token-monitor-rust/pull/73) · [Results](WINDOWS_CLAUDE_LIMITS.md)
- [x] **10.3 Account and quota history.** Save local Codex quota readings for the verified user and workspace and support explicit Claude Code capture profiles. Verify isolation and restart. [Issue #74](https://github.com/The-Minion-oOo/token-monitor-rust/issues/74) · [PR #75](https://github.com/The-Minion-oOo/token-monitor-rust/pull/75) · [Results](WINDOWS_QUOTA_HISTORY.md)
- [x] **10.4 Explicit Codex account switching.** Preview and confirm a signed-in Codex profile for Rust quota checks. Test cancellation, failed switches, and restart with isolated profiles. [Issue #76](https://github.com/The-Minion-oOo/token-monitor-rust/issues/76) · [PR #77](https://github.com/The-Minion-oOo/token-monitor-rust/pull/77) · [Results](WINDOWS_CODEX_PROFILES.md)
- [x] **10.5 Subscription plans and renewals.** Save prices and billing periods for Codex and Claude Code. Verify monthly and annual renewal dates, overrides, cancellations, and saved prices. [Issue #78](https://github.com/The-Minion-oOo/token-monitor-rust/issues/78) · [PR #79](https://github.com/The-Minion-oOo/token-monitor-rust/pull/79) · [Results](WINDOWS_SUBSCRIPTIONS.md)
- [x] **10.6 Top-ups and usage value.** Record dated top-ups and balances, show Codex credits, and compare each provider’s monthly charges with estimated API cost. [Issue #80](https://github.com/The-Minion-oOo/token-monitor-rust/issues/80) · [PR #81](https://github.com/The-Minion-oOo/token-monitor-rust/pull/81) · [Results](WINDOWS_TOP_UPS.md)
- [x] **10.7 Supported proxy handling.** Configure the Codex child process to use a saved proxy and verify loopback routing and separate account histories. [Issue #82](https://github.com/The-Minion-oOo/token-monitor-rust/issues/82) · [PR #83](https://github.com/The-Minion-oOo/token-monitor-rust/pull/83) · [Results](WINDOWS_CODEX_PROXY.md)

## Full desktop coverage

### 11. Remaining tool and provider matrix

- [x] **11.1 Tool registration and coverage matrix.** Record source paths, platform limits, and required usage, quota, and session-detail checks against the pinned release. [Issue #84](https://github.com/The-Minion-oOo/token-monitor-rust/issues/84) · [PR #85](https://github.com/The-Minion-oOo/token-monitor-rust/pull/85) · [Coverage matrix](PROVIDER_COVERAGE.md)
- [x] **11.2 Database-backed sources.** Test usage from OpenCode, Hermes, and Goose, including the session details the reference supports. [Issue #86](https://github.com/The-Minion-oOo/token-monitor-rust/issues/86) · [PR #87](https://github.com/The-Minion-oOo/token-monitor-rust/pull/87) · [Results](WINDOWS_DATABASE_SOURCES.md)
- [x] **11.3 Account usage exports.** Import Cursor family usage exports and verify updates and duplicate handling. [Issue #88](https://github.com/The-Minion-oOo/token-monitor-rust/issues/88) · [PR #89](https://github.com/The-Minion-oOo/token-monitor-rust/pull/89) · [Results](WINDOWS_CURSOR_EXPORTS.md)
- [x] **11.4 IDE and extension usage.** Test GitHub Copilot, Cline, Kilo, Zed, Kiro, and Antigravity log discovery and reporting. [Issue #90](https://github.com/The-Minion-oOo/token-monitor-rust/issues/90) · [PR #91](https://github.com/The-Minion-oOo/token-monitor-rust/pull/91) · [Results](WINDOWS_IDE_SOURCES.md)
- [x] **11.5 CLI usage.** Test Gemini CLI, Amp, Factory Droid, Kimi, Qwen, and Grok Build using source fixtures. [Issue #92](https://github.com/The-Minion-oOo/token-monitor-rust/issues/92) · [PR #93](https://github.com/The-Minion-oOo/token-monitor-rust/pull/93) · [Results](WINDOWS_CLI_SOURCES.md)
- [x] **11.6 Agent sessions.** Test local usage from Pi, Oh My Pi, OmO Native, and OpenClaw and verify supported session details. [Issue #94](https://github.com/The-Minion-oOo/token-monitor-rust/issues/94) · [PR #95](https://github.com/The-Minion-oOo/token-monitor-rust/pull/95) · [Results](WINDOWS_AGENT_SESSIONS.md)
- [x] **11.7 Desktop usage sources.** Test Cherry Studio, LM Studio, MiMo, Muse, and Unsloth using their supported local data. [Issue #96](https://github.com/The-Minion-oOo/token-monitor-rust/issues/96) · [PR #97](https://github.com/The-Minion-oOo/token-monitor-rust/pull/97) · [Results](WINDOWS_DESKTOP_SOURCES.md)
- [x] **11.8 Regional and workspace tools.** Test CodeBuddy, WorkBuddy, Qoder, Proma, CatPaw, and ZCode, including supported session details. [Issue #98](https://github.com/The-Minion-oOo/token-monitor-rust/issues/98) · [PR #99](https://github.com/The-Minion-oOo/token-monitor-rust/pull/99) · [Results](WINDOWS_REGIONAL_SOURCES.md)
- [x] **11.9 Additional CLI sessions.** Test Command Code, Reasonix, DeepSeek Harness, Devin, and fx, including archived or compressed data where supported. [Issue #100](https://github.com/The-Minion-oOo/token-monitor-rust/issues/100) · [PR #101](https://github.com/The-Minion-oOo/token-monitor-rust/pull/101) · [Results](WINDOWS_CLI_ARCHIVES.md)
- [x] **11.10 Additional CLI usage sources.** Test MiniMax Code, Mistral Vibe, Prime Agent, Jcode, Junie, and OpenCodeReview. [Issue #102](https://github.com/The-Minion-oOo/token-monitor-rust/issues/102) · [PR #103](https://github.com/The-Minion-oOo/token-monitor-rust/pull/103) · [Results](WINDOWS_EXTRA_CLI_SOURCES.md)
- [ ] **11.11 Tool quotas.** All 21 provider IDs have fixture results. Live accounts and alternate sign-in methods remain open. [Issue #104](https://github.com/The-Minion-oOo/token-monitor-rust/issues/104) · [PR #105](https://github.com/The-Minion-oOo/token-monitor-rust/pull/105) · [Results](WINDOWS_TOOL_QUOTAS.md)
- [x] **11.12 API and cloud-provider quotas.** Add OpenRouter key and credit checks, Ollama Cloud API balances, Volcengine plan quotas through Ark CLI and configured third-party balances. Live account acceptance belongs to 11.15. [Issue #106](https://github.com/The-Minion-oOo/token-monitor-rust/issues/106) · [PR #107](https://github.com/The-Minion-oOo/token-monitor-rust/pull/107) · [Results](WINDOWS_CLOUD_QUOTAS.md)
- [ ] **11.13 Web and desktop account quotas.** Nine providers have fixture results, including a local TypeSafe billing import. Live testing and remaining sign-in methods are open. [Issue #108](https://github.com/The-Minion-oOo/token-monitor-rust/issues/108) · [PR #109](https://github.com/The-Minion-oOo/token-monitor-rust/pull/109) · [Results](WINDOWS_WEB_QUOTAS.md)
- [ ] **11.14 Windows Subsystem for Linux.** Codex, Claude, a closed Hermes export and eleven more file sources have WSL2 results. MiniMax Code and Hermes passed stop and restart. Cached sessions show a stopped-distribution message without waking WSL. More file layouts and databases remain open. [Issue #110](https://github.com/The-Minion-oOo/token-monitor-rust/issues/110) · [PR #111](https://github.com/The-Minion-oOo/token-monitor-rust/pull/111) · [PR #236](https://github.com/The-Minion-oOo/token-monitor-rust/pull/236) · [PR #258](https://github.com/The-Minion-oOo/token-monitor-rust/pull/258) · [Results](WINDOWS_WSL_USAGE.md)
- [ ] **11.15 Provider acceptance.** The Windows fixtures cover all 44 usage rows, all 34 quota rows and 10 session-detail rows. The Windows package workflow checks the evidence table and both registries. Live accounts, alternate sign-in methods and untested host paths remain open. [Issue #112](https://github.com/The-Minion-oOo/token-monitor-rust/issues/112) · [PR #113](https://github.com/The-Minion-oOo/token-monitor-rust/pull/113) · [PR #220](https://github.com/The-Minion-oOo/token-monitor-rust/pull/220) · [Evidence by tool](PROVIDER_COVERAGE.md)

### 12. Multi-device desktop sync

- [x] **12.1 Rust desktop client.** Connect to an existing Hub, load a snapshot, and recover live updates after reconnect. [Issue #114](https://github.com/The-Minion-oOo/token-monitor-rust/issues/114) · [PR #115](https://github.com/The-Minion-oOo/token-monitor-rust/pull/115) · [Results](WINDOWS_DESKTOP_HUB_CLIENT.md)
- [x] **12.2 Saved Hubs and switching.** Persist connections and verify that data and credentials follow the selected Hub. [Issue #116](https://github.com/The-Minion-oOo/token-monitor-rust/issues/116) · [PR #117](https://github.com/The-Minion-oOo/token-monitor-rust/pull/117) · [Results](WINDOWS_SAVED_HUBS.md)
- [x] **12.3 Host uploads.** Accept snapshots and updates from a producer, reply with acknowledgments, and recover after a rejected revision. [Issue #118](https://github.com/The-Minion-oOo/token-monitor-rust/issues/118) · [PR #119](https://github.com/The-Minion-oOo/token-monitor-rust/pull/119) · [Results](WINDOWS_HUB_UPLOADS.md)
- [x] **12.4 Multi-device views and removal.** Show combined and per-device usage, keep stale devices visible and clear their usage on removal. [Issue #120](https://github.com/The-Minion-oOo/token-monitor-rust/issues/120) · [PR #121](https://github.com/The-Minion-oOo/token-monitor-rust/pull/121) · [Results](WINDOWS_HUB_DEVICES.md)
- [x] **12.5 History and date-range requests.** Combine shared history and verify inclusive dates and partial coverage. [Issue #122](https://github.com/The-Minion-oOo/token-monitor-rust/issues/122) · [PR #123](https://github.com/The-Minion-oOo/token-monitor-rust/pull/123) · [Results](WINDOWS_HUB_HISTORY.md)
- [x] **12.6 Project requests.** Combine shared project labels and verify All Time pages, replacement and removal. [Issue #124](https://github.com/The-Minion-oOo/token-monitor-rust/issues/124) · [PR #125](https://github.com/The-Minion-oOo/token-monitor-rust/pull/125) · [Results](WINDOWS_HUB_PROJECTS.md)
- [ ] **12.7 Shared settings and account labels.** Two-client edits, conflicts, and restart are verified. Codex, Notion, OpenDesign, Volcengine Ark, Z.ai Team, and Qoder use verified shared labels. Generated replays cover Ark plan order, Z.ai Team projects, and Qoder's separate global and China accounts. Matching and ordering for other quota cards remain open. [Issue #126](https://github.com/The-Minion-oOo/token-monitor-rust/issues/126) · [PR #127](https://github.com/The-Minion-oOo/token-monitor-rust/pull/127) · [PR #145](https://github.com/The-Minion-oOo/token-monitor-rust/pull/145) · [PR #206](https://github.com/The-Minion-oOo/token-monitor-rust/pull/206) · [PR #229](https://github.com/The-Minion-oOo/token-monitor-rust/pull/229) · [PR #256](https://github.com/The-Minion-oOo/token-monitor-rust/pull/256) · [Results](WINDOWS_HUB_SHARED_SETTINGS.md)
- [x] **12.8 Privacy controls and desktop interoperability.** Native Codex title consent and revocation, named and daily Hub pages, and Windows uploads of aggregate usage and session ranges are verified against both Hubs. [Issue #146](https://github.com/The-Minion-oOo/token-monitor-rust/issues/146) · [PR #154](https://github.com/The-Minion-oOo/token-monitor-rust/pull/154) · [Results](WINDOWS_SAVED_HUBS.md)

### 13. Standalone Hub, agent, and mobile interoperability

- [x] **13.1 Standalone Rust Hub.** Start the Hub without the desktop app and verify authenticated uploads, streams, and restart behavior. [Issue #155](https://github.com/The-Minion-oOo/token-monitor-rust/issues/155) · [PR #156](https://github.com/The-Minion-oOo/token-monitor-rust/pull/156) · [Setup](STANDALONE_HUB.md)
- [x] **13.2 Rust headless agent.** Collect and upload from a server and from WSL. Verify restart and offline recovery. [Issue #157](https://github.com/The-Minion-oOo/token-monitor-rust/issues/157) · [PR #158](https://github.com/The-Minion-oOo/token-monitor-rust/pull/158) · [Setup](HEADLESS_AGENT.md)
- [x] **13.3 Node Hub interoperability.** Verify the packaged desktop, both headless agents and compact history recovery against the two Hubs. [Issue #159](https://github.com/The-Minion-oOo/token-monitor-rust/issues/159) · [PR #160](https://github.com/The-Minion-oOo/token-monitor-rust/pull/160) · [Results](WINDOWS_HUB_UPLOADS.md)
- [x] **13.4 Cloudflare Worker Hub interoperability.** Verify Windows and agent sharing, session ranges, compact recovery, and stored history across a restart of the pinned Worker. [Issue #161](https://github.com/The-Minion-oOo/token-monitor-rust/issues/161) · [PR #162](https://github.com/The-Minion-oOo/token-monitor-rust/pull/162) · [Results](WINDOWS_HUB_UPLOADS.md#cloudflare-worker-hub)
- [x] **13.5 iOS widget route.** Verify the Scriptable and Widgy request formats, usage and costs, and authorization against the pinned Worker. [Issue #163](https://github.com/The-Minion-oOo/token-monitor-rust/issues/163) · [PR #164](https://github.com/The-Minion-oOo/token-monitor-rust/pull/164) · [Results](WINDOWS_HUB_UPLOADS.md#ios-widget-requests)
- [ ] **13.6 Android on a physical phone.** Pair the released companion with a separate Rust Hub and verify snapshots, live updates, reconnect, and history over a private route. [Issue #165](https://github.com/The-Minion-oOo/token-monitor-rust/issues/165)

### 14. macOS desktop

- [x] **14.1 Native macOS window and menu bar.** Build the native window and menu bar on Apple silicon and Intel, and replay local usage in Home and Dashboard. [Issue #166](https://github.com/The-Minion-oOo/token-monitor-rust/issues/166) · [PR #167](https://github.com/The-Minion-oOo/token-monitor-rust/pull/167) · [Build steps](../README.md#build-the-macos-app)
- [x] **14.2 macOS appearance and controls.** Save theme, zoom, window modes and shortcuts. Verify native window state, shortcut conflicts, profile restart, and Start at Login status. [Issue #168](https://github.com/The-Minion-oOo/token-monitor-rust/issues/168) · [PR #169](https://github.com/The-Minion-oOo/token-monitor-rust/pull/169) · [macOS setup](../README.md#build-the-macos-app)
- [x] **14.3 Notch Panel.** Show running and waiting Codex sessions in the optional panel and verify camera geometry, pill behavior, and updates while Home is hidden. [Issue #170](https://github.com/The-Minion-oOo/token-monitor-rust/issues/170) · [PR #171](https://github.com/The-Minion-oOo/token-monitor-rust/pull/171) · [macOS setup](../README.md#build-the-macos-app)
- [x] **14.4 macOS Edge Dock.** Verify the native dock and replay monitor changes, auto-hide, and active-app fullscreen. Physical display and fullscreen checks are part of macOS acceptance. [Issue #172](https://github.com/The-Minion-oOo/token-monitor-rust/issues/172) · [PR #173](https://github.com/The-Minion-oOo/token-monitor-rust/pull/173) · [macOS setup](../README.md#build-the-macos-app)
- [x] **14.5 macOS floating surfaces.** Verify the movable bubble and separate menu-bar and bubble usage layouts across updates and restarts. [Issue #174](https://github.com/The-Minion-oOo/token-monitor-rust/issues/174) · [PR #175](https://github.com/The-Minion-oOo/token-monitor-rust/pull/175) · [macOS setup](../README.md#build-the-macos-app)
- [ ] **14.6 macOS acceptance.** The named AppKit controls passed on both packaged builds. Physical checks still cover VoiceOver, keyboard and pointer delivery, sign-in, display changes, and fullscreen Spaces. [Issue #176](https://github.com/The-Minion-oOo/token-monitor-rust/issues/176) · [PR #177](https://github.com/The-Minion-oOo/token-monitor-rust/pull/177)

### 15. Linux desktop

- [x] **15.1 Native Linux window and shared views.** Open Home and Dashboard on X11 and Wayland. Replay date ranges, edits, retained local logs, and scanner recovery. [Issue #178](https://github.com/The-Minion-oOo/token-monitor-rust/issues/178) · [PR #179](https://github.com/The-Minion-oOo/token-monitor-rust/pull/179) · [Linux setup](../README.md#build-the-linux-app)
- [x] **15.2 Linux tray and launch behavior.** Replay tray actions, host reconnect, X11 window restoration, and the opt-in sign-in entry. Physical desktop and sign-in checks are part of Linux acceptance. [Issue #180](https://github.com/The-Minion-oOo/token-monitor-rust/issues/180) · [PR #181](https://github.com/The-Minion-oOo/token-monitor-rust/pull/181) · [Linux setup](../README.md#build-the-linux-app)
- [x] **15.3 Settings and credential storage.** Verify theme and zoom, keyring-backed Hub tokens, restart, replacement, removal, and the unavailable-keyring path. [Issue #182](https://github.com/The-Minion-oOo/token-monitor-rust/issues/182) · [PR #183](https://github.com/The-Minion-oOo/token-monitor-rust/pull/183) · [Linux setup](../README.md#build-the-linux-app)
- [x] **15.4 AppImage packaging.** Build and test the Linux x64 AppImage and verify its bundled scanner. [Issue #184](https://github.com/The-Minion-oOo/token-monitor-rust/issues/184) · [PR #185](https://github.com/The-Minion-oOo/token-monitor-rust/pull/185) · [Linux setup](../README.md#build-the-linux-app)
- [ ] **15.5 Linux desktop acceptance.** The packaged app passed in hosted Xfce X11 and Sway Wayland sessions. Native FUSE launch and sign-in on physical Linux still need testing. [Issue #186](https://github.com/The-Minion-oOo/token-monitor-rust/issues/186) · [PR #187](https://github.com/The-Minion-oOo/token-monitor-rust/pull/187)

### 16. Platform and opt-in integrations

- [ ] **16.1 WidgetKit.** Both builds constructed the three widget views and checked their data and snapshot timing. Apple silicon also rendered the layouts. Intel rendering and gallery refresh on a signed install still need testing. [Issue #188](https://github.com/The-Minion-oOo/token-monitor-rust/issues/188) · [PR #189](https://github.com/The-Minion-oOo/token-monitor-rust/pull/189)
- [ ] **16.2 iCloud sync.** Two isolated profiles passed combined totals, delayed transfers, and conflict handling. Live delivery between two Macs signed into the same iCloud account still needs testing. [Issue #190](https://github.com/The-Minion-oOo/token-monitor-rust/issues/190) · [PR #191](https://github.com/The-Minion-oOo/token-monitor-rust/pull/191)
- [x] **16.3 Provider status view.** Check the 12 supported sources on Windows, macOS, and Linux. Verify manual and scheduled refresh, source selection, and failure recovery. [Issue #192](https://github.com/The-Minion-oOo/token-monitor-rust/issues/192) · [PR #193](https://github.com/The-Minion-oOo/token-monitor-rust/pull/193)
- [ ] **16.4 Discord Rich Presence.** Opt-in, shared fields, reconnect, and clearing passed with a local test receiver. The activity still needs checking in a signed-in Discord desktop client. [Issue #194](https://github.com/The-Minion-oOo/token-monitor-rust/issues/194) · [PR #195](https://github.com/The-Minion-oOo/token-monitor-rust/pull/195)

### 17. Existing plugins

- [x] **17.1 Plugin compatibility spike.** Compare Quota alerts and two other Javis packages, verify the package hashes, and record the native adapter approach. [Plugin compatibility](PLUGIN_COMPATIBILITY.md) · [Issue #196](https://github.com/The-Minion-oOo/token-monitor-rust/issues/196) · [PR #197](https://github.com/The-Minion-oOo/token-monitor-rust/pull/197)
- [x] **17.2 Plugin UI and placement.** Review a package on the Plugins page, mount the verified Quota alerts view in Settings, and show the placements declared by other packages. [Issue #198](https://github.com/The-Minion-oOo/token-monitor-rust/issues/198) · [PR #199](https://github.com/The-Minion-oOo/token-monitor-rust/pull/199)
- [x] **17.3 Optional plugin backends.** Start and stop the Windows Codex alert adapter from the saved settings. Verify low quota, recovery, and restart behavior with a verified session reading. [Issue #200](https://github.com/The-Minion-oOo/token-monitor-rust/issues/200) · [PR #201](https://github.com/The-Minion-oOo/token-monitor-rust/pull/201)
- [x] **17.4 Plugin acceptance.** Verify Quota alerts, OpenAI API Credit, and the placement fixture across the desktop builds. Record what each package can do in Rust. [Plugin compatibility](PLUGIN_COMPATIBILITY.md) · [Issue #202](https://github.com/The-Minion-oOo/token-monitor-rust/issues/202) · [PR #203](https://github.com/The-Minion-oOo/token-monitor-rust/pull/203)

### 18. Migration and release acceptance

- [x] **18.1 Localization.** Verify desktop language selection, translated workspace controls, usage formats, and the Settings picker on Windows, macOS, and Linux. [Issue #204](https://github.com/The-Minion-oOo/token-monitor-rust/issues/204) · [PR #207](https://github.com/The-Minion-oOo/token-monitor-rust/pull/207)
- [x] **18.2 Import from the existing desktop app.** Preview and import language, display size, and archived daily tokens into a separate Rust profile. [Issue #208](https://github.com/The-Minion-oOo/token-monitor-rust/issues/208) · [PR #209](https://github.com/The-Minion-oOo/token-monitor-rust/pull/209)
- [ ] **18.3 Installation and signing.** Replay the Windows ZIP, macOS bundles, and Linux AppImage from per-user locations. Publisher-signed packages and macOS notarization still need verification. [Issue #210](https://github.com/The-Minion-oOo/token-monitor-rust/issues/210) · [PR #211](https://github.com/The-Minion-oOo/token-monitor-rust/pull/211)
- [x] **18.4 Upgrades and rollback.** Test Windows archived history across upgrade, failed launch, and backup restore. Replay earlier and newer profiles on macOS and Linux. [Issue #212](https://github.com/The-Minion-oOo/token-monitor-rust/issues/212) · [PR #213](https://github.com/The-Minion-oOo/token-monitor-rust/pull/213)
- [x] **18.5 Final parity matrix.** Link the verified workflows, replay both Codex switching scopes, and record the remaining platform and provider gaps. [Desktop parity matrix](DESKTOP_PARITY.md) · [Issue #214](https://github.com/The-Minion-oOo/token-monitor-rust/issues/214) · [PR #215](https://github.com/The-Minion-oOo/token-monitor-rust/pull/215)
- [x] **18.6 Final performance comparison.** Replay equivalent workloads against Javis on Windows, macOS, and Linux and publish the results with Preview 5. [Issue #216](https://github.com/The-Minion-oOo/token-monitor-rust/issues/216) · [PR #217](https://github.com/The-Minion-oOo/token-monitor-rust/pull/217) · [Results](https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag/v0.1.0-preview.5)

## Testing a preview

If a workflow behaves differently in the Rust preview, open an issue with the preview version, operating system, and steps to reproduce it. [Windows preview](WINDOWS_PORTABLE.md) · [Project issues](https://github.com/The-Minion-oOo/token-monitor-rust/issues)
