# Benchmarks and replays

The scripts here create generated usage, run the app with it in temporary profiles and measure it. Some run in the checks on GitHub, and the fixtures are also used by the Rust tests. The raw results of older runs are in the history of the repository, and the pages with their summaries link to them there.

## Repeat the replay

Use the extracted preview and the executable of Javis's Windows desktop app. Both commands run the same generated workload in temporary profiles.

```powershell
uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python benchmarks/windows_baseline.py `
  --app rust --history --exe 'C:\path\to\token-monitor-rust.exe' --scale large `
  --starts 8 --updates 8 --idle-seconds 20 --live-runs 2 --output "$env:TEMP\rust-preview.json"

uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python benchmarks/windows_baseline.py `
  --app electron --exe 'C:\path\to\Token Monitor.exe' --scale large `
  --starts 8 --updates 8 --idle-seconds 20 --live-runs 2 --output "$env:TEMP\desktop.json"
```

Add `--help` to see the other options.
