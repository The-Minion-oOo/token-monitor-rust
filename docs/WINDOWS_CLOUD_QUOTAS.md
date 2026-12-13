# Cloud quotas on Windows

Open **Tool quotas** from the Windows page menu. OpenRouter and Ollama use a key for one check. Volcengine uses the active Ark CLI profile.

| Connection | Reports |
| --- | --- |
| OpenRouter key usage | The selected key’s daily, weekly, monthly and total spend. Any effective budget appears separately from the key’s own cap. |
| OpenRouter account credits | The remaining credits for the account or organization that the Management key can read. |
| Ollama Cloud | Legacy session and weekly limits or the current monthly included allowance, plus the separate purchased credit wallet. |
| Volcengine Ark | Personal Coding Plan and Agent Plan quota windows for the active CLI profile. |

[OpenRouter key endpoint](https://openrouter.ai/docs/api/api-reference/api-keys/get-current-key) · [OpenRouter credits endpoint](https://openrouter.ai/docs/api/api-reference/credits/get-credits) · [Ollama balance endpoint](https://docs.ollama.com/api/balance) · [Ark CLI usage command](https://github.com/volcengine/ark-cli/blob/v1.0.74/skills/arkcli-usage/references/arkcli-usage-plan.md)

A normal OpenRouter key goes to the key usage endpoint. Account credits are a separate check for a Management key. OpenRouter’s daily, weekly and monthly key readings expire at their UTC boundaries. Ollama’s monthly reset applies to the included allowance. Purchased credit is its own balance. Ark runs `arkcli usage plan --format json` from the native Windows CLI. A failed plan leaves a working sibling visible.

## Fixture replay

I ran the Rust checks and Javis v0.108.0 against the same synthetic responses. The OpenRouter replay returns a denied response for the other route so an ordinary key can still show usage and the Management key can still show a balance. The Ollama inputs cover both account formats. The Ark replay returns CLI fixtures for two plans and one partial failure.

| Check | Rust | Javis v0.108.0 |
| --- | --- | --- |
| OpenRouter monthly key cap | 32.5% used | 32.5% used |
| OpenRouter account credits | USD 74.75 remaining | USD 74.75 remaining |
| Ollama monthly allowance | 27.5% used, USD 72.50 included, USD 25.00 purchased | 27.5% used, USD 72.50 included, USD 25.00 purchased |
| Ollama legacy | 25% session, 60% weekly, USD 0.00 purchased | 25% session, 60% weekly, USD 0.00 purchased |
| Volcengine Coding Plan | 15% 5-hour, 25% weekly | 15% 5-hour, 25% weekly |
| Volcengine Agent Plan | 25% 5-hour, 0% monthly | 25% 5-hour, 0% monthly |

[Fixture inputs](../benchmarks/cloud_quota_fixtures.json) · [Javis replay](../benchmarks/cloud_quota_reference.cjs) · [Rust checks](../src/windows/tool_limits/cloud_tests.rs)

The checks used generated responses. Live account verification belongs to provider acceptance. Volcengine currently runs through Ark CLI profiles. A standalone signed Volcengine API connection and Ollama’s web session remain separate coverage gaps. [Provider acceptance](PARITY_CHECKLIST.md#11-remaining-tool-and-provider-matrix)



## Windows usage regression

I reran the 3,160-log Codex and Claude Code history benchmark using build f119e060533de7c3920d85acfcb8215c08e21a9c and the pinned Tokscale scanner. The test ran on Windows build 26300 with a Ryzen 7 9800X3D. Account checks were idle during the run.

| Measurement | Result | Samples |
| --- | ---: | ---: |
| Cold usage ready | 3,467.5 ms median | 2 |
| Warm usage ready | 232.5 ms median | 2 |
| Live usage update | 1,964 ms median | 4 edits |
| Dashboard private memory | 141.1 MiB | 5-second interval |
| Hidden private memory | 142.1 MiB | 5-second interval |
| Hidden CPU | 21.9 CPU seconds per minute | 5-second interval, extrapolated |

[Raw Windows results](../benchmarks/windows_cloud_quotas_legacy_rust_results.json) · [Benchmark runner](../benchmarks/windows_baseline.py)
