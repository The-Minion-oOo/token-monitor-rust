# Scheduled usage exports on Windows

Open **Settings → Collection → Data export** and turn on **Auto-export to a folder**. Click **Choose folder…**, then pick **Auto-export frequency** and **Auto-export range**. Each change saves right away. The label beside the switch reads **Not set** until there is a folder, then **● Active**. The frequency can be 30 seconds, 1 minute, 5 minutes, 15 minutes, 30 minutes, or 60 minutes.

![Current schedule controls in Collection.](assets/windows-settings-scheduled-export.jpg)

[Original test capture](assets/windows-scheduled-exports.jpg)

The schedule runs while Token Monitor is in the tray and resumes when the app starts again. It waits for the current reports for the selected range. **All ranges** is the default and keeps the four Javis files up to date. A schedule that was saved before keeps its range. With a Hub, **Auto-export devices** chooses whose usage the files have. [Devices](WINDOWS_MANUAL_EXPORTS.md#devices) The file names stay the same, such as `token-monitor-export.json`, or `token-monitor-today.csv` and `token-monitor-today.json` for a single range. The files use the same rows and USD costs as a manual export. If they already match the current report, Windows leaves them alone, including after restart. Either all files of an export are replaced or none. The status under the range shows a write failure and the app retries at the next check. [Manual exports](WINDOWS_MANUAL_EXPORTS.md)

## Compare with Javis

I ran both packaged Windows apps with the same generated Codex and Claude Code logs, custom model rates, and a thirty-second interval. Javis v0.108.0 exported its usual set of files in local mode. I compared its Today rows with the Rust files. [Javis export format](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/export.md)

| Scheduled Today export | Tokens in both apps | Estimated USD in both apps |
| --- | ---: | ---: |
| Initial fixture | 400 | $0.00300 |
| After a new Claude Code turn | 660 | $0.00476 |

Both apps resumed from saved settings. The Javis build rewrote its output after restart. Rust kept both file timestamps when the report was unchanged and also skipped an idle check while hidden. The Rust files matched the manual export byte for byte. I locked the CSV and JSON in separate attempts. Windows reported both failures, preserved the previous files, and replaced both after the locks cleared. [Scheduled replay output](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_scheduled_exports_results.json)

```powershell
foreach ($engine in 'electron', 'rust') {
    uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_scheduled_exports.py $engine `
        --output "$env:TEMP\windows-scheduled-exports-$engine.json"
    if ($LASTEXITCODE -ne 0) { throw "$engine scheduled export replay failed" }
}
```

## Code cleanup

I reviewed the 24 Rust source files already in the build before adding the scheduler. Manual and scheduled exports now share range selection, serialization, the background writer, and atomic file staging. The scheduler uses the collector's existing reports, so it does not launch a separate scan at each interval.

## Large Windows replay

I repeated the 3,160-session Windows benchmark on build 26300 with the pinned Tokscale scanner. Scheduled exports were off for this replay. Each app completed eight fresh launches, eight launches with saved profiles, and sixteen live updates. Today’s totals matched at every update. Rust also checked Yesterday, This Month, and Last 30 Days.

| Median | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today | 4.49 s | 3.34 s |
| Existing profile to Today | 1.71 s | 0.22 s |
| New turn to Today | 2.63 s | 1.94 s |
| Private memory, open | 770 MiB | 123 MiB |
| Private memory, hidden | 606 MiB | 125 MiB |

Open memory includes the whole app process tree with the Javis dashboard or Rust Home visible. The slowest live update took 2.763 s on Javis and 1.963 s on Rust. In the two 20-second hidden samples, Javis used 1.177 and 1.131 CPU-seconds per minute and Rust used 5.962 and 6.443. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_scheduled_exports_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_scheduled_exports_rust_results.json) · [Replay setup](../benchmarks/README.md#repeat-the-replay)
