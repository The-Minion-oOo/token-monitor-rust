# ClinePass quotas on Windows

Turn on **Cline** under **Settings → AI Tool Limits** and add an account with a ClinePass API key. Windows sends the key to `api.cline.bot` with redirects disabled. The saved key is encrypted for the current Windows user. [Add a provider](WINDOWS_TOOL_QUOTAS.md)

## Fixture replay

I replayed a generated plan response in Rust and Javis v0.108.0 (`ef5387ae6b5f3fb0a00cbf2343cf9f18bdf1d7d4`). Both returned the same windows, percentages and resets.

| Plan window | Used | Reset in the fixture |
| --- | ---: | --- |
| 5-hour | 12.5% | January 1, 2027 at 04:00 UTC |
| Weekly | 100% | January 4, 2027 at 00:00 UTC |
| Monthly | 0% | — |

The fixture includes duplicate, unknown and unused rows. I checked that Windows keeps the last valid duplicate, keeps an explicit zero and skips rows without usage. Windows shows an unavailable reading when the account returns no plan and reports separate errors for rejected credentials and throttling.

[Fixture input](../benchmarks/clinepass_quota_fixture.json) · [Javis replay](../benchmarks/clinepass_quota_reference.cjs) · [Javis results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/clinepass_quota_reference_results.json) · [Rust checks](../src/windows/tool_limits/coding_tests.rs)

The route follows Javis’s ClinePass reader. The credit balance and the paid spend of the month came later. [PR #600](https://github.com/The-Minion-oOo/token-monitor-rust/pull/600) Live ClinePass accounts and local Cline sign-in remain open. [Reference provider notes](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/cline.md) · [Tool quotas issue](https://github.com/The-Minion-oOo/token-monitor-rust/issues/104)

## Large Windows benchmark

I reran the 3,160-log Codex and Claude Code workload on Windows build 26300 with a Ryzen 7 9800X3D. The Rust build was `ab4723c421c0b623716352eb6a6c842ba8309bda`. The scanner matched the earlier Javis run. Quota checks were idle during the replay.

| Measurement | Result | Samples |
| --- | ---: | --- |
| Cold usage ready | 3,672 ms median | 2 starts |
| Warm usage ready | 227.5 ms median | 2 starts |
| Live usage update | 1,986.5 ms median | 4 edits |
| Dashboard private memory | 139.7 MiB | 5-second interval |
| Hidden private memory | 141.5 MiB | 5-second interval |
| Hidden CPU | 27.1 CPU seconds per minute | 5-second interval, extrapolated |

[Raw Windows benchmark](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_clinepass_quotas_large_rust.json) · [Earlier matched Windows comparison](WINDOWS_CODING_PLAN_QUOTAS.md#large-windows-benchmark) · [Benchmark runner](../benchmarks/windows_baseline.py)
