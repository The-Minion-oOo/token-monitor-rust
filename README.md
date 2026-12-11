<h1 align="center">Token Monitor Rust</h1>

<p align="center">
  <a href="docs/ROADMAP.md">Roadmap</a> ·
  <a href="docs/WINDOWS_BASELINE.md">Windows benchmark</a> ·
  <a href="https://github.com/The-Minion-oOo/token-monitor-rust/issues">Project issues</a> ·
  <a href="https://github.com/The-Minion-oOo/token-monitor-android">Android companion</a>
</p>

## Token Monitor for the desktop, in Rust

I use Javis’s Token Monitor every day and built the Android companion to check it from my phone. This project is my attempt to rebuild the desktop app in Rust, keep those workflows, and measure how much faster and lighter it can be.

The first target is Windows. I’ll benchmark the released desktop app, then build a tray prototype that shows today’s usage for Codex and Claude Code and updates when a new turn finishes. Both apps will use the same test data and the same version of Tokscale. [Desktop release used for the comparison](https://github.com/Javis603/token-monitor/releases/tag/v0.108.0)

## Project status

The [first Windows baseline](docs/WINDOWS_BASELINE.md) records launch time, idle resource use and how quickly new turns appear. The roadmap covers desktop feature parity, compatibility with the existing Android app, and the work to support macOS and Linux. [Read the roadmap](docs/ROADMAP.md)
