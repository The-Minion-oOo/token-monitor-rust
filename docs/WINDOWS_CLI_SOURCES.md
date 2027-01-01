# CLI usage on Windows

Windows usage includes Gemini CLI, Amp, Factory Droid, Kimi, Qwen and Grok Build. Kimi CLI, Code and Work feed the same Kimi row. Grok Build has its own row in usage and history.

Gemini CLI, Kimi Code and Grok Build follow their configured home directories. Kimi Work reads its Windows session directory, including a shared directory configured by Kimi Desktop. Amp reads legacy thread files and existing synced exports. With **Settings → Collection → Ask Amp for its threads** on, the bundled Tokscale gets the threads of the Amp account once an hour through Amp’s own program, which has the sign-in. This is off by default. The private scanner view preserves export timestamps so Tokscale can choose between overlapping thread copies. [Coverage matrix](PROVIDER_COVERAGE.md)

## Windows replay

I used generated files with the same pinned Tokscale binary in Rust and Javis v0.108.0’s usage normalization. Five tools matched across usage, output, cache and model counts.

| Tool | Javis normalization | Rust |
| --- | ---: | ---: |
| Gemini CLI | 37 | 37 |
| Amp | 22 | 22 |
| Factory Droid | 135 | 135 |
| Kimi | 280 | 280 |
| Qwen | 10,180 | 10,300 |
| Grok Build | 250 | 250 |

The Qwen record reports 10,300 tokens. Tokscale splits its output into 180 regular output tokens and 120 reasoning tokens. Rust counts both buckets and shows 300 output tokens. The pinned Javis normalizer omits those 120 reasoning tokens from its output and total for Qwen. [Tokscale Qwen reader](https://github.com/Javis603/tokscale/blob/f939029b4bc8f48412127890c1b9297b83024a26/crates/tokscale-core/src/sessions/qwen.rs) · [Javis normalizer](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/history.js)

The replay found three Kimi sessions and picked up a second update after switching the Kimi Work directory. Amp kept 16 tokens from the prior day. Replacing a cached Amp export with the same size and timestamp moved Today from 22 to 32 tokens in 4.67 seconds in one run. A conflicting thread in the private cache marked the Hub reading stale until collection could recover. Rust left the original export intact. [Replay script](../benchmarks/windows_cli_sources.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_cli_sources_results.json)
