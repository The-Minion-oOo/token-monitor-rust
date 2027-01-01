# Additional CLI usage on Windows

Windows usage includes MiniMax Code, Mistral Vibe, Prime Agent, Jcode, Junie, OpenCodeReview, Raven and Augment Code. Mistral Vibe appears as one tool row from Tokscale's `vibe` source. Windows follows configured MiniMax, Vibe and Jcode storage and reads Prime Agent's session directory setting from files up to 128 KiB for live collection. [Coverage matrix](PROVIDER_COVERAGE.md)

## Raven and Augment Code

Both came with Javis v0.112.0 and Tokscale 4.27.1. They are tracked by default, also inside WSL.

| Tool | Generated records | Tokens |
| --- | --- | ---: |
| Raven | One call, and the copy Raven logs for its subagent | 175 |
| Augment Code | One completed turn | 1,257 |

Raven's copy of a subagent call doesn't count again, and its reasoning tokens count apart from the output. Only completed Augment Code turns count, and it records no reasoning tokens. Its cost is an estimate from the model's public price, not its credits. [Generated home](../benchmarks/windows_wsl_sources.py)

## Windows replay

I used generated records with the same Windows scanner in Rust and Javis v0.108.0's normalizer.

| Tool | Javis normalization | Rust |
| --- | ---: | ---: |
| MiniMax Code | 73 | 76 |
| Mistral Vibe | 28 | 28 |
| Prime Agent | 27 | 27 |
| Jcode | 38 | 38 |
| Junie | 37 | 37 |
| OpenCodeReview | 16 | 16 |

One MiniMax request records three reasoning tokens outside regular output. The other includes its reasoning in output. Tokscale emits only the separate three as a reasoning bucket. Rust counts those three and reports the sum of the two original totals. [MiniMax reader](https://github.com/Javis603/tokscale/blob/f939029b4bc8f48412127890c1b9297b83024a26/crates/tokscale-core/src/token_monitor/mcode.rs) · [Javis normalizer](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/history.js)

A Jcode journal correction moved Today from 38 to 45 tokens in 4.69 seconds in one run. Prime Agent moved from 27 to 29 tokens after switching directories and to 31 after a second edit in the new directory. Junie kept 28 tokens priced at zero and nine unpriced tokens. Replayed copies of its usage record counted once. [Replay script](../benchmarks/windows_extra_cli_sources.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_extra_cli_sources_results.json)
