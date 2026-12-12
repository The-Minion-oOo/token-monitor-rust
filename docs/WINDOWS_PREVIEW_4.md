# Android pairing and Windows preview 4 benchmark

I added **Android Sync** to the Windows Settings page. Choose a local address, start sharing, then enter the address and generated secret in **Add Hub** on Android. Windows protects the secret under the current account and keeps the chosen address and sharing state when the app restarts. [Pairing steps](ANDROID_HUB.md#pair-from-windows-settings)

![Windows and Android pairing steps, with launch time, update time and private memory for Javis and Rust. The table below gives the measured values.](assets/windows-preview-4-pairing.svg)

## Pairing with Javis and Rust

Javis v0.108.0 puts the host under **Settings → Multi-device Sync → Host hub on this device**. It generates a secret and lists LAN URLs, including Tailscale when available. Rust puts the host under **Settings → Android Sync** and starts sharing on the address the user selects. Both use the existing Android app’s address and secret fields. Rust’s Hub serves usage from this Windows device. [Javis host setup](https://github.com/Javis603/token-monitor/blob/v0.108.0/README.md#multi-device-sync)

## Large Windows replay

The installed Javis v0.108.0 app and the extracted preview 4 ZIP ran on the same Windows 11 build 26300. Both used the pinned Tokscale 4.24.0 executable and equivalent copies of the 3,160-session Codex and Claude Code fixture. Both Hubs were off. Each app completed eight fresh starts, eight starts using a saved profile, and two replays of eight turns. Every visible Today total matched. Rust also verified Yesterday, This Month, and Last 30 Days.

| Median | Javis v0.108.0 | Rust preview 4 |
| --- | ---: | ---: |
| Fresh profile to Today | 4.61 s | 3.33 s |
| Existing profile to Today | 1.69 s | 0.21 s |
| New turn to Today | 2.62 s | 1.92 s |
| Private memory, open | 770 MiB | 117 MiB |
| Private memory, hidden | 603 MiB | 123 MiB |

Rust made all three additional date ranges available in a median 10.00 s on a fresh profile and 0.37 s on an existing profile. Memory is the sum across the app and its child processes. Each open and hidden CPU window lasted 20 seconds. Open CPU readings were 0.61 / 0.38 for Javis and 0.00 / 0.00 for Rust, in CPU-seconds per minute. Hidden CPU was 0.66 / 0.61 for Javis and 5.37 / 5.08 for Rust. Rust used less memory and more CPU in these hidden samples. The short samples do not identify which work caused the difference.

The tested ZIP SHA-256 was `647e1563b7ada6e749d73ac2f6a969eab7ac5647d3f1b74a6862b81e5164e615`. [Javis run data](../benchmarks/windows_preview_4_electron_results.json) · [Rust run data](../benchmarks/windows_preview_4_rust_results.json) · [Replay commands](WINDOWS_PORTABLE_BENCHMARK.md#repeat-the-replay)
