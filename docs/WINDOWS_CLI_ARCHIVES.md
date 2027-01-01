# CLI archives on Windows

Windows usage includes Command Code, Reasonix, DeepSeek Harness, Devin and fx. Devin CLI and Desktop share one tool row. Reasonix stats feed aggregate usage, and native Reasonix sessions use their own metadata, telemetry and event files. DeepSeek Harness session details open the highest versioned log in a session folder, including Zstandard logs with multiple frames. [Coverage matrix](PROVIDER_COVERAGE.md)

## Windows replay

I used generated files and the same Windows Tokscale binary in Rust and Javis v0.108.0's usage normalizer.

| Tool | Javis normalization | Rust |
| --- | ---: | ---: |
| Command Code | 47 | 47 |
| Reasonix | 120 | 120 |
| DeepSeek Harness | 394 | 394 |
| Devin | 118 | 118 |
| fx | 38 | 38 |

Tokscale 4.27.1 counts Command Code as 40. That tool's prompt already contains its seven cached tokens, and 4.24.0 counted them twice.

The DeepSeek Harness total includes 350 tokens from the older archive. The same 37-token request appears in both versions and is counted once. The current detail view shows 44 tokens, including a paid assistant attempt that does not increase the reply count. A new compressed frame moved the Hub total from 394 to 405 tokens in 4.67 seconds in one run. The reader also kept the valid prefix when the final compressed frame was incomplete.

Two Reasonix detail cases matched the reference. The older event format showed recorded per-turn usage. The current snapshot showed replies with per-turn usage unavailable. The Hub reported $0.025 from Command Code and $0.01 from fx. [Replay script](../benchmarks/windows_cli_archives.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_cli_archives_results.json)
