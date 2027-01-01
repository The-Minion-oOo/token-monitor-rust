# Agent sessions on Windows

Pi, Oh My Pi, OmO Native and OpenClaw appear in usage, history and the Hub. Pi, Oh My Pi and OmO Native also show prompt groups and per-turn token details. Tool usage, compaction, branch summaries and cache warming contribute to usage without increasing the assistant reply count.

OmO Native follows its configured task storage and reads older Senpi sessions. OpenClaw reads the local session stores supported by the bundled scanner, including legacy transcripts and the agent database. [Coverage matrix](PROVIDER_COVERAGE.md)

## Windows replay

I used generated sessions with the same pinned Tokscale binary in Rust and Javis v0.108.0's normalizer. I also compared Rust's session breakdown with Javis's session detail reader.

| Tool | Javis normalization | Rust |
| --- | ---: | ---: |
| Pi | 88 | 88 |
| Oh My Pi | 20 | 20 |
| OmO Native | 53 | 53 |
| OpenClaw | 35 | 40 |

Tokscale reported 23 input tokens, 7 regular output tokens, 3 cache-read tokens, 2 cache-write tokens and 5 reasoning tokens for OpenClaw. The pinned Javis normalizer omits those 5 reasoning tokens from output and the total. Rust reports 12 output tokens and 40 total. [Tokscale reasoning split](https://github.com/Javis603/tokscale/blob/f939029b4bc8f48412127890c1b9297b83024a26/crates/tokscale-core/src/sessions/utils.rs) · [Javis normalizer](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/history.js)

The detail comparison covered five sessions, including a nested Oh My Pi worker and an OmO task child in a configured directory. The Pi session kept two reply groups and the billed operations inside the first group. A live update moved OmO Native from 53 to 60 tokens in 4.66 seconds in one run and added a row to the open task child. [Replay script](../benchmarks/windows_agent_sessions.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_agent_sessions_results.json)
