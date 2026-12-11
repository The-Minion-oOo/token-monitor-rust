# Windows portable preview benchmark

I ran the extracted Rust preview and Javis’s packaged desktop v0.108.0 on Windows 11 build 26300 with a Ryzen 7 9800X3D. Both used the same pinned Tokscale binary and fresh copies of the 3,160-session Codex and Claude Code fixture. The Rust run used the scanner beside the executable in the extracted folder, with no scanner override.

![Windows portable preview startup, live update latency, and private memory. Values are listed in the table below.](assets/windows-portable-benchmark.png)

| Median | Javis desktop v0.108.0 | Rust portable v0.1.0-preview.1 |
| --- | ---: | ---: |
| Fresh profile to Today | 5.07 s | 3.47 s |
| Existing profile to Today | 2.02 s | 0.21 s |
| New turn to Today | 2.65 s | 1.94 s |
| Open private memory | 782 MiB | 116 MiB |
| Hidden private memory | 643 MiB | 122 MiB |

Each app completed eight fresh starts, eight starts reusing the profiles, and two replays of eight new turns. Each visible Today result matched the fixture. The Rust run also checked Yesterday, This Month, and Last 30 Days. All three ranges were ready in a median 8.44 seconds on fresh profiles and 0.37 seconds on existing profiles.

Memory is sampled across each app and its child processes. The open measurement compares the desktop dashboard with the Rust Today window. Each idle state was sampled twice for 20 seconds. Open CPU readings in the desktop runs were 0.424 and 12.451 CPU seconds per minute, so the chart focuses on timing and memory. A separate short launch check may have overlapped the second Rust replay. The measurements use the host’s existing OS caches.

## Repeat the replay

Use the extracted preview and the installed Windows desktop v0.108.0 executable. Both commands run the same generated workload in temporary profiles.

```powershell
uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python benchmarks/windows_baseline.py `
  --app rust --history --exe 'C:\path\to\token-monitor-rust.exe' --scale large `
  --starts 8 --updates 8 --idle-seconds 20 --live-runs 2 --output "$env:TEMP\rust-preview.json"

uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python benchmarks/windows_baseline.py `
  --app electron --exe 'C:\path\to\Token Monitor.exe' --scale large `
  --starts 8 --updates 8 --idle-seconds 20 --live-runs 2 --output "$env:TEMP\desktop.json"
```

The replay used ZIP SHA-256 `257bc04d6ba95ca87166bac41ad91b83bb9f0f9a55ba1eba6ccffcb9b1adcf5e`. The raw results include the executable and scanner hashes, sample counts, and update timings. [Rust run data](../benchmarks/windows_portable_rust_results.json) · [Desktop run data](../benchmarks/windows_portable_electron_results.json)
