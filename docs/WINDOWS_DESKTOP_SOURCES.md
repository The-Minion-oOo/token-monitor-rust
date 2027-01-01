# Desktop usage on Windows

Windows usage includes Cherry Studio, LM Studio, MiMo, Muse Code and Unsloth. MiMo Code and MiMo Desktop share one tool row while retaining the cost evidence from each source. Cherry Studio reads the current and legacy transcripts alongside the chat usage database. When both transcript folders contain the same session path, the bundled scanner takes the current copy. [Coverage matrix](PROVIDER_COVERAGE.md)

## Windows replay

I used generated records and the same Windows Tokscale binary in Rust and Javis v0.108.0's normalizer.

| Tool | Javis normalization | Rust |
| --- | ---: | ---: |
| Cherry Studio | 1,244 | 1,244 |
| LM Studio | 130 | 140 |
| MiMo | 111 | 111 |
| Muse Code | 123 | 123 |
| Unsloth | 177 | 182 |

Tokscale splits 10 LM Studio and 5 Unsloth reasoning tokens from regular output. Rust includes those tokens in output and total usage. The pinned Javis normalizer omits them. [LM Studio reader](https://github.com/Javis603/tokscale/blob/f939029b4bc8f48412127890c1b9297b83024a26/crates/tokscale-core/src/sessions/lmstudio.rs) · [Unsloth reader](https://github.com/Javis603/tokscale/blob/f939029b4bc8f48412127890c1b9297b83024a26/crates/tokscale-core/src/sessions/unsloth.rs) · [Javis normalizer](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/history.js)

The Hub reported $0.01 of Cherry Studio charges with 44 unpriced tokens, and $0.08 for MiMo. LM Studio was fully priced at zero. Unsloth's local chat and API use were also priced at zero, with 15 cloud tokens left unpriced. A new LM Studio request moved its Hub total from 140 to 193 tokens in 4.69 seconds in one run. [Replay script](../benchmarks/windows_desktop_sources.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_desktop_sources_results.json)

The 3,160-session legacy fixture passed on the same build. Five fresh starts took 3.38 to 3.47 seconds and one took 10.45 seconds. Both runs are included. [Initial legacy run](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_desktop_sources_legacy_rust_results.json) · [Legacy retest](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_desktop_sources_legacy_retest_results.json)
