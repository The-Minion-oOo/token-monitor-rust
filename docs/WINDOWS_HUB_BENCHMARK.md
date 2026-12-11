# Windows Hub live-sync benchmark

![Bar charts comparing Windows desktop Hub CPU, memory, SSE bytes per update, and update latency. Exact values appear below.](assets/windows-hub-benchmark.png)

| Metric | Javis desktop v0.108.0 | Rust prototype |
| --- | ---: | ---: |
| CPU (% of one logical core) | 0.97 | 0.44 |
| Private memory (MiB) | 442.7 | 115.9 |
| SSE body per update (bytes) | 9,763 | 2,677 |
| Append to verified update (ms) | 2,292 | 1,556 |
| Initial subscribed snapshot (bytes) | 14,981 | 8,676 |
| Reconnected snapshot (bytes) | 15,013 | 8,681 |

## Workload

I ran the test on Windows 11 Home build 26300 with a Ryzen 7 9800X3D and 16 logical processors. Each app ran three times in its own temporary profile with a random port and secret. The runs alternated between Javis’s app and Rust, starting with Javis’s app. Both apps showed the usage widget and kept the dashboard closed. Rust used its benchmark switch to show the widget at startup. The Android emulator was stopped during these runs. Both used the same Tokscale scanner bundled with the Windows release. The installed Electron executable reported product version 0.108.0.0.

Each run started with one synthetic Codex session and one Claude session totaling 350 tokens. After verifying those tokens over SSE and allowing 15 seconds for background work, the harness opened one loopback stream with Android’s version 4 header. It appended three 210-token Claude turns, with a two-second pause before each append. It checked each resulting Today total, reconnected, and verified the final 980-token total on a fresh subscription.

CPU and private memory cover the app process tree, including observed scanner children, from opening the measured subscription through reconnect. Samples are roughly 50 ms apart plus enumeration time. CPU is sampled user plus system time divided by elapsed time. A busy logical core is 100%. Short-lived processes can escape sampling. The table takes the median of three run-level CPU values and the median of three run-level median memory values. The other metrics are medians over nine updates or three snapshots per app.

Stream size counts decoded HTTP body bytes read through the matching SSE event, including framing and any intervening events. HTTP headers, chunk framing, TCP, and TLS are excluded. Latency runs from immediately before the log append through receipt and verification of the expected Today total. The desktop release includes richer usage data and additional features. The Rust Hub shares a smaller aggregate payload. These results describe the complete apps on this loopback workload, including their scan and publish timing.

## Reproduce

From the repository root on Windows, build Rust with `cargo build --release --locked` and install the harness dependencies in a Python environment with `python -m pip install psutil websocket-client jsonpatch`. Run the following pair three times. The packaged Electron Hub binds its ephemeral port on all interfaces and requires the generated bearer secret. Use a machine where that bind is appropriate.

```powershell
$desktop = Join-Path $env:LOCALAPPDATA 'Programs/token-monitor'
$scanner = Join-Path $desktop 'resources/app.asar.unpacked/node_modules/@tokscale/cli-win32-x64-msvc/bin/tokscale.exe'
python benchmarks/windows_hub.py electron "$desktop/Token Monitor.exe"
python benchmarks/windows_hub.py rust ./target/release/token-monitor-rust.exe --scanner $scanner
```

The [individual run measurements](../benchmarks/windows_hub_results.json) include sample counts, durations, and all update sizes and latencies. The Rust implementation was commit `481424b`. The measured Rust executable had SHA-256 `c32c7da4d56786659c08132bde28e520c37bf7f546c7e32f0c0027f74d78afaf`. The installed Electron executable had SHA-256 `a2b28ba932ddf3ad71b1035b84d784342c0bd05c9bb1141da20f49298fb7ce1d`. Its `resources/app.asar` SHA-256 was `99a41e9c254d4fcdd54dee37b1b1858998276b172e63ac7a05a047f0bcb36415`, and the shared scanner SHA-256 was `050ef2bd36af86adc7c135c909bbde3b3a0a1026a43ed3c0acabaf23b2c78b37`.
