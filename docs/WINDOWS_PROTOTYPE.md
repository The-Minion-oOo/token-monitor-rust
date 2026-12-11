# Windows tray prototype

I built the first Rust window around today’s Codex and Claude Code usage. The app stays in the tray after you close the window and refreshes when those tools write a new turn. Open a recent session to see its models and token breakdown. [Prototype issue](https://github.com/The-Minion-oOo/token-monitor-rust/issues/2)

## Run the prototype

Build on Windows x64 with Rust 1.95 or later and the Microsoft C++ build tools.

```powershell
cargo build --release --locked
.\target\release\token-monitor-rust.exe
```

Click the **Token Monitor Rust** tray icon to open or hide the usage window. The tray menu has **Open usage**, **Refresh**, and **Quit**. The window’s **Recent sessions** list shows up to 40 sessions for today. Click a row to expand its model and token breakdown.

The app looks for `tokscale.exe` beside its own executable first, then in the standard Windows installation of Token Monitor. To use a different copy, pass `--scanner` and its executable path. The prototype has its own scanner cache under `%LOCALAPPDATA%\TokenMonitorRust\tokscale`. It uses offline scans of local logs. [Windows preview](WINDOWS_PORTABLE.md) · [Pinned Tokscale build](https://github.com/Javis603/token-monitor/blob/v0.108.0/scripts/vendor/tokscale.json)

```powershell
.\target\release\token-monitor-rust.exe --scanner 'C:\path\to\tokscale.exe'
```

## Windows comparison

I replayed the [desktop baseline](WINDOWS_BASELINE.md) on the same Windows PC with the same small and large fixtures, Tokscale binary, and process-tree sampler. The Rust prototype renders a compact Today view. The released desktop app renders its dashboard and also maintains history, more usage ranges, and other desktop features. These measurements describe the two builds at their current scope.

Both startup timers stop at the expected total in the usage window. Live updates time an appended turn to the expected total in the open view. The Electron runner polls the DOM. The Rust runner listens for the rendered total over its local test process output. Short scanner children can fall between the 50 ms resource samples.

### Timing

| Median time | Small desktop | Small Rust | Large desktop | Large Rust |
| --- | ---: | ---: | ---: | ---: |
| Fresh profile to expected total | 1.19 s | 0.34 s | 4.54 s | 3.48 s |
| Existing profile to expected total | 0.76 s | 0.30 s | 1.69 s | 0.61 s |
| New turn to expected total | 2.21 s | 1.55 s | 2.63 s | 1.94 s |

Each app has 36 measured launches and 32 verified turns. Fresh Rust launches ranged from 0.28 to 0.38 seconds on the small fixture and 3.33 to 3.69 seconds on the large fixture. All turns produced the expected total. In each replay, the small workload grew from 350 to 1,750 tokens and the large workload grew from 28,000 to 29,400.

### Resource use

Memory is the sum of private bytes across each app’s process tree. CPU is seconds of CPU time per minute, sampled during two 20-second idle windows per state. The desktop’s open view is the dashboard. The prototype’s open view is the Today window.

| Measurement | Small desktop | Small Rust | Large desktop | Large Rust |
| --- | ---: | ---: | ---: | ---: |
| Median private memory, open | 592 MiB | 114 MiB | 749 MiB | 116 MiB |
| Median private memory, hidden | 542 MiB | 120 MiB | 594 MiB | 124 MiB |
| Median idle CPU, open | 0.42 | 0.42 | 0.35 | 0.38 |
| Median idle CPU, hidden | 0.33 | 0.00 | 1.11 | 0.00 |
| Highest sampled private memory during updates | 642 MiB | 120 MiB | 854 MiB | 144 MiB |

The open prototype used 81% less private memory on the small fixture and 85% less on the large fixture. Open idle CPU was close on this machine. The sampler observed zero CPU time in the prototype’s short hidden windows. On large fresh launches, the scanner itself reached 76.7 MiB under the desktop app and 76.2 MiB under the prototype.

Rust release executable SHA-256 `cde907c4965923251db568522b7f3470606fb33d0e7dd90d8d6af2da65b510e2`. The Windows build and scanner SHA-256 match the [desktop benchmark setup](WINDOWS_BASELINE.md#setup).

## Verification

- Ran formatting, Clippy, the accounting test, and Windows debug and release builds.
- Inspected the native usage window and opened a synthetic session. Its detail showed the expected model, input and output counts.
- Verified ordinary startup settled with the usage window hidden and the window’s Close button hid it. A separate app-driven check hid and reopened the native window, detected a new Claude transcript while hidden, and quit cleanly.

## Run the replay

Build the release executable and set `$scanner` to the Tokscale path from the baseline installation. The runner generates the fixtures, uses a temporary scanner cache, and checks every visible total before recording the timing. Start both runs on the same local calendar day.

```powershell
$scanner = 'C:\path\to\tokscale.exe'
uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python benchmarks/windows_baseline.py `
  --app rust --exe target/release/token-monitor-rust.exe --scanner $scanner `
  --scale small --starts 10 --updates 8 --idle-seconds 20 --live-runs 2 `
  --output "$env:TEMP\token-monitor-rust-small.json"

uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python benchmarks/windows_baseline.py `
  --app rust --exe target/release/token-monitor-rust.exe --scanner $scanner `
  --scale large --starts 8 --updates 8 --idle-seconds 20 --live-runs 2 `
  --output "$env:TEMP\token-monitor-rust-large.json"
```
