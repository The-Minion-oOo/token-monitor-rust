# Windows desktop baseline

I measured the packaged Windows release of Token Monitor v0.108.0 as the baseline for the Rust app. The benchmark uses generated Codex and Claude Code logs and checks that the visible token total matches the fixture on startup and after every new turn. [Desktop release](https://github.com/Javis603/token-monitor/releases/tag/v0.108.0) · [Benchmark issue](https://github.com/The-Minion-oOo/token-monitor-rust/issues/1)

## Setup

- Windows 11 x64 build 26300 on an 8-core desktop with about 32 GiB RAM and the Balanced power plan.
- Local collection with live updates and history enabled. Limits, plugins, WSL and the Edge Dock are disabled. The regular widget is open on startup and hidden for the tray measurement.
- Separate app profiles, source directories and scanner caches. Tokscale reads a seeded local pricing cache. The packaged app still runs its normal release check. The daily installation was running outside the measured process tree.
- The small fixture has two sessions and 350 tokens today. The large fixture has 3,160 sessions across 30 days, including 160 sessions and 28,000 tokens today. A scripted Codex turn adds 140 tokens and a Claude Code turn adds 210.

| Release file | SHA-256 |
| --- | --- |
| `app.asar` | `99a41e9c254d4fcdd54dee37b1b1858998276b172e63ac7a05a047f0bcb36415` |
| `tokscale.exe` | `050ef2bd36af86adc7c135c909bbde3b3a0a1026a43ed3c0acabaf23b2c78b37` |

## Results

### Startup

| Fixture and profile | Successful launches | Median to the expected total | Observed range | Median of sampled process-tree peaks |
| --- | ---: | ---: | ---: | ---: |
| Small, fresh | 10 | 1.19 s | 1.14–1.23 s | 572 MiB |
| Small, existing | 10 | 0.76 s | 0.72–1.12 s | 504 MiB |
| Large, fresh | 8 | 4.54 s | 4.49–4.61 s | 643 MiB |
| Large, existing | 8 | 1.69 s | 1.68–1.80 s | 608 MiB |

The scanner’s highest sampled private memory before the first correct total was 4.0 MiB on the small fresh starts and 76.7 MiB on the large fresh starts. The sampler observed the scanner on 8 of 10 small fresh starts and all 8 large fresh starts. The collector restart file was present for all 10 small existing-profile launches and absent for the 8 large ones. Both reused their scanner and app profiles.

### Idle

| Fixture and window state | Median private memory | CPU seconds per minute |
| --- | ---: | ---: |
| Small, dashboard open | 592 MiB | 0.28–0.56 |
| Small, main window hidden | 542 MiB | 0.24–0.42 |
| Large, dashboard open | 749 MiB | 0.33–0.38 |
| Large, main window hidden | 594 MiB | 0.61–1.60 |

### New turns

| Fixture | Verified turns | Median to the expected dashboard total | Observed range | Highest sampled process-tree memory |
| --- | ---: | ---: | ---: | ---: |
| Small | 16 | 2.21 s | 2.18–2.24 s | 642 MiB |
| Large | 16 | 2.63 s | 2.56–2.68 s | 854 MiB |

All 32 updates matched the expected totals. Across each eight-turn replay the small fixture went from 350 to 1,750 tokens, and the large fixture went from 28,000 to 29,400. The highest sampled scanner memory during updates was 4.0 MiB on the small fixture and 17.1 MiB on the large one.

## How I measured

**Startup** measures process launch to the first observation of the expected total in the visible main widget. Fresh starts use a new app profile on an already-running Windows session. Existing-profile starts reuse the previous run’s files and may display a saved snapshot before the next scan. The runner uses a fixed widget position and the Chromium flag to disable backgrounding of occluded windows.

**Idle** samples the complete benchmark process tree with the dashboard open and with the main window hidden. Each workload uses two 20-second windows in each state. Private memory is process private commit summed across the tree. CPU is CPU seconds per minute across the same processes. One CPU second per minute is about 1.7% of one logical CPU.

**Live updates** measure a scripted file append to the first observation of the new total on the dashboard. The delay includes the app’s file-watch debounce, collection and dashboard rendering. The runner polls the renderer and samples the process tree with a 50 ms target interval. Short scanner processes and memory peaks can fall between samples, so the sampled peaks are lower bounds.

I excluded pilot runs while setting up the visibility check. The report uses the repeat runs with the same settings for both workloads.

## Run it again

Install the packaged Windows v0.108.0 release. From the repository root, use Python 3.11 or later and `uv`. Point `$exe` at the installed `Token Monitor.exe`.

```powershell
$exe = 'C:\path\to\Token Monitor.exe'
uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python benchmarks/windows_baseline.py `
  --exe $exe --scale small --starts 10 --updates 8 --idle-seconds 20 --live-runs 2 `
  --output "$env:TEMP\token-monitor-small.json"

uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python benchmarks/windows_baseline.py `
  --exe $exe --scale large --starts 8 --updates 8 --idle-seconds 20 --live-runs 2 `
  --output "$env:TEMP\token-monitor-large.json"
```

Run the two workloads in sequence. The output records the app bundle and scanner checksums, raw timing samples, and token totals. Keep the display awake and avoid interacting with the benchmark windows while the runner is measuring them.
