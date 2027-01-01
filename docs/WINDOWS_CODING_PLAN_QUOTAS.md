# Kimi Code and GLM quotas on Windows

Turn on the provider for your key under **Settings → AI Tool Limits** and add an account. GLM Personal has separate Global and China options. For GLM Team, enter the organization and project IDs too. The app sends the key to the selected HTTPS host only. The saved key is encrypted for the current Windows user. [Add a provider](WINDOWS_TOOL_QUOTAS.md)

| Connection | Host | Reports |
| --- | --- | --- |
| Kimi Code | `api.kimi.com` | Five-hour and monthly usage on newer plans and five-hour and weekly usage on older plans |
| GLM Personal Global | `api.z.ai` | Coding and MCP allowances when returned |
| GLM Personal China | `open.bigmodel.cn` | Coding and MCP allowances when returned |
| GLM Team | `open.bigmodel.cn` | Coding allowance for the selected organization and project |

[Kimi plan windows](https://www.kimi.com/code/docs/en/kimi-code/membership) · [Z.ai Personal usage](https://docs.z.ai/devpack/extension/usage-query-plugin) · [BigModel Personal usage](https://docs.bigmodel.cn/cn/coding-plan/extension/usage-query-plugin) · [GLM Team reference](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/providers/zaiteam/limits.js)

## Fixture replay

I replayed the same five generated responses through Windows and Javis v0.108.0 (`ef5387ae6b5f3fb0a00cbf2343cf9f18bdf1d7d4`). These are percentages used. Both readers returned the same readings and reset times for these fixtures.

| Fixture | 5-hour | Weekly | Monthly | MCP |
| --- | ---: | ---: | ---: | ---: |
| Kimi Code, older plan | 25% | 37.5% | — | — |
| Kimi Code, current plan | 62.5% | — | 100% | — |
| GLM Personal Global | 37.5% | 60% | — | 20% |
| GLM Personal China | 25% | — | — | — |
| GLM Team | 20% | — | — | — |

The Kimi monthly fixture uses 125% of the shared allowance. The meter stops at 100%, with 87.5% from Kimi and 37.5% from Code shown in the breakdown. I also checked that Windows keeps a declared weekly period separate from a five-hour period, shows a single meter for duplicate GLM five-hour periods, and treats a negative reading as unavailable.

[Fixture inputs](../benchmarks/coding_plan_quota_fixtures.json) · [Javis replay](../benchmarks/coding_plan_quota_reference.cjs) · [Javis results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/coding_plan_quota_reference_results.json) · [Rust checks](../src/windows/tool_limits/coding_tests.rs)

Run the reference replay with Node against a checkout of v0.108.0 and its locked dependencies. On Windows, run `cargo test --locked tool_limits` for the Rust fixture and request checks.

## Account checks still open

Live Kimi and GLM accounts and the overseas Kimi host still need separate checks. ZCode’s own key stays unread, because ZCode encrypts it. [What I left out](WINDOWS_TOOL_QUOTAS.md#background-checks) [Tool quotas issue](https://github.com/The-Minion-oOo/token-monitor-rust/issues/104)

## Large Windows benchmark

I reran both apps on Windows build 26300 with a Ryzen 7 9800X3D, the same Tokscale binary and 3,160 generated Codex and Claude Code logs. The Rust build was `2621b42bc8a7ade22c9f73954e42f30452365d50`. Quota checks were idle. Both apps reported the expected tokens on all four edits.

| Measurement | Rust | Javis v0.108.0 | Samples |
| --- | ---: | ---: | --- |
| Cold usage ready | 3,639.5 ms median | 5,700.5 ms median | 2 starts each |
| Warm usage ready | 239.5 ms median | 2,090.5 ms median | 2 starts each |
| Live usage update | 2,000 ms median | 2,695 ms median | 4 edits each |
| Dashboard private memory | 141.8 MiB | 774.5 MiB | 5-second interval each |
| Hidden private memory | 141.9 MiB | 705.6 MiB | 5-second interval each |
| Hidden CPU | 21.7 CPU seconds per minute | 3.6 CPU seconds per minute | 5-second interval each, extrapolated |

Memory includes the app and its child processes. The raw Rust runs also record when the three history ranges were ready. The short sample reports the CPU cost of this replay, which includes work after the dashboard is hidden. [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_coding_plan_quotas_legacy_rust_results.json) · [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_coding_plan_quotas_large_javis.json) · [Benchmark runner](../benchmarks/windows_baseline.py)
