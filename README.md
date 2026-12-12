<h1 align="center">Token Monitor Rust</h1>

<p align="center">
  <a href="docs/WINDOWS_PORTABLE.md">Windows preview</a> ·
  <a href="docs/ROADMAP.md">Roadmap</a> ·
  <a href="docs/PARITY_CHECKLIST.md">Parity checklist</a> ·
  <a href="docs/WINDOWS_PROTOTYPE.md">Windows prototype</a> ·
  <a href="docs/WINDOWS_HISTORY.md">Usage history</a> ·
  <a href="docs/ANDROID_HUB.md">Android Hub</a> ·
  <a href="docs/WINDOWS_BASELINE.md">Desktop baseline</a> ·
  <a href="https://github.com/The-Minion-oOo/token-monitor-rust/issues">Project issues</a> ·
  <a href="https://github.com/The-Minion-oOo/token-monitor-android">Android companion</a>
</p>

## Token Monitor for the desktop, in Rust

I use Javis’s Token Monitor every day and built the Android companion to check it from my phone. This project is my attempt to rebuild the desktop app in Rust, keep those workflows, and measure how much faster and lighter it can be.

The first Windows prototype shows today’s Codex and Claude Code usage from the tray. You can open a recent session to see its models and token breakdown. The comparison uses the same Tokscale build and synthetic source files as the released desktop baseline. [Windows prototype and measurements](docs/WINDOWS_PROTOTYPE.md)

## Project status

The portable Windows x64 preview comes with the pinned Tokscale scanner. Extract the ZIP and open `token-monitor-rust.exe`. [Windows preview setup](docs/WINDOWS_PORTABLE.md) · [Preview benchmark](docs/WINDOWS_PORTABLE_BENCHMARK.md)

Windows includes Yesterday, This Month, and Last 30 Days, with a daily usage chart and saved totals. The All Time view shows lifetime token counts and estimated cost from the Codex and Claude Code logs still available to Tokscale. [Usage history and cost](docs/WINDOWS_HISTORY.md) · [Roadmap](docs/ROADMAP.md)

Open **Sessions** to find a Codex or Claude Code session by title, project, model, ID, or date. Open **Turns** for the token breakdown of each turn. [Session titles and turn details](docs/WINDOWS_SESSION_DETAILS.md)

Open **Dashboard** for daily usage trends by tool or model and searchable project totals. [Windows dashboard and projects](docs/WINDOWS_DASHBOARD.md) · [Model trends and weekly ranges](docs/WINDOWS_MODEL_TRENDS.md)

Open **Dashboard → Activity** for the usage calendar, streaks, and daily totals. [Windows activity calendar](docs/WINDOWS_ACTIVITY.md)

Open **Settings → Home** to choose the default usage range, arrange sections, or show the live token rate for Codex and Claude Code. [Windows Home](docs/WINDOWS_HOME.md) · [Live token rate](docs/WINDOWS_LIVE_RATE.md)

Open **Settings → Appearance** to choose a theme and text size or arrange the tool rows in Home and Dashboard summaries. [Windows appearance and tool rows](docs/WINDOWS_APPEARANCE.md)

Open **Settings → Tray** to pick the usage range and choose which token, cost, and local Codex quota readouts appear in the Windows tray. [Windows tray readouts](docs/WINDOWS_TRAY_READOUTS.md)

Open **Settings → Edge Dock** for a left or right screen rail with hover cards for Today, recent sessions, and local Codex quota. [Windows Edge Dock](docs/WINDOWS_EDGE_DOCK.md)

Open **Settings → Models** to give a model a display name or set its own token rates. The Windows cost views and Android Hub use the updated estimates. [Windows model pricing](docs/WINDOWS_MODEL_PRICING.md)

Open **Settings → Currency** to show estimated costs in your preferred currency. Use the downloaded rate or enter your own. [Windows display currency](docs/WINDOWS_DISPLAY_CURRENCY.md)

Open **Settings → Collection** to add Codex and Claude Code source folders, choose when Windows checks them, or pause the local archive. [Windows collection settings](docs/WINDOWS_COLLECTION.md)

Use **Data export** on the same tab to save a usage range as CSV or JSON. [Windows usage exports](docs/WINDOWS_MANUAL_EXPORTS.md)

Use **Scheduled export** to keep both files up to date in a folder while Token Monitor runs. [Windows scheduled exports](docs/WINDOWS_SCHEDULED_EXPORTS.md)

Open **Settings → Android Sync** from the Windows tray to pair with the existing Android companion. The optional Rust Hub serves local Windows totals and live updates. [Android Hub setup](docs/ANDROID_HUB.md)
