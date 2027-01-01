# Cloud quotas on Windows

Turn on a provider under **Settings → AI Tool Limits**. OpenRouter, Ollama and Vercel use a saved key. Volcengine uses the active Ark CLI profile. [Add a provider](WINDOWS_TOOL_QUOTAS.md)

| Connection | Reports |
| --- | --- |
| OpenRouter key usage | The limit of the selected key, with its spend of today, the week, the month and all time in one row. Any effective budget appears separately from the key’s own cap. |
| OpenRouter account credits | The remaining credits for the account or organization that the Management key can read. |
| Ollama Cloud | Legacy session and weekly limits or the current monthly included allowance, plus the separate purchased credit wallet. |
| Vercel | What is left of a Token Pass and of its five-hour cap, and the ordinary AI Gateway credits. |
| Volcengine Ark | Personal Coding Plan and Agent Plan quota windows for the active CLI profile. |
| New API | Account balance with an access token or token quota with a model key, using the instance’s reported unit conversion. |
| Sub2API | The signed-in account balance using its access token. |
| Custom balance API | An HTTPS GET to the configured path with a selected balance field, currency and divisor. |

[OpenRouter key endpoint](https://openrouter.ai/docs/api/api-reference/api-keys/get-current-key) · [OpenRouter credits endpoint](https://openrouter.ai/docs/api/api-reference/credits/get-credits) · [Ollama balance endpoint](https://docs.ollama.com/api/balance) · [Ark CLI usage command](https://github.com/volcengine/ark-cli/blob/v1.0.74/skills/arkcli-usage/references/arkcli-usage-plan.md)

A normal OpenRouter key goes to the key usage endpoint. Account credits are a separate check for a Management key. OpenRouter’s daily, weekly and monthly key readings expire at their UTC boundaries. Ollama’s monthly reset applies to the included allowance. Purchased credit is its own balance. Ark runs `arkcli usage plan --format json` from the native Windows CLI. A failed plan leaves a working sibling visible.

Vercel needs a standard AI Gateway API key, not one that belongs to a Token Pass only. The pass and the credits run out on their own, so each has its own row and can be hidden on its own under **Visible usage items**. When the gateway says that nothing is left, it does so with status 402, and the app reads that answer too. Without a monthly amount in the answer, the app takes five times the five-hour cap, which is what the standard pass has. The key goes only to `ai-gateway.vercel.sh`. I have tested this with made-up answers, not with a real key. [Vercel API keys](https://vercel.com/docs/ai-gateway/authentication-and-byok/api-keys)

For self-hosted instances, enter the HTTPS server address before pasting a key. New API account mode accepts the optional numeric user ID required by older servers. If the server omits its conversion rate, Windows shows the original quota units. Custom mode supports Bearer and X-API-Key headers and optional used and total fields. A check stays at the entered host and port, including when the server sends a redirect. [New API token usage](https://github.com/QuantumNous/new-api-docs/blob/main/docs/api/token-usage.md) · [Sub2API authenticated account route](https://github.com/Wei-Shaw/sub2api/blob/main/backend/internal/server/routes/auth.go#L252)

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
| New API account | USD 2.50 remaining | USD 2.50 remaining |
| New API model key | USD 1.50 remaining | USD 1.50 remaining |
| Sub2API account | USD 4.25 remaining | USD 4.25 remaining |
| Custom balance, divisor 100 | EUR 2.50 remaining | EUR 2.50 remaining |

A New API account also asks its server for what was spent today, in seven days and this month. Where a day begins between two whole hours of UTC, the server can’t tell the days apart, so the app doesn’t ask. A Sub2API account shows the spend of this month and in total. When a server doesn’t answer that, the balance still shows.

A Sub2API access token ends after a while. With the optional refresh token beside it, the app gets the next pair when the server answers 401. A refresh token counts once, so the app first makes sure that it can save the next pair, saves it, and only then reads the balance. Don’t use the same refresh token in another app or in a second profile, because one would use up the other’s.

When only one third-party account is set up and it has a name, Limits, Home and the Dashboard show that name in place of **Third-party APIs**. Home and the Dashboard put the provider before it when provider names are on.

[Fixture inputs](../benchmarks/cloud_quota_fixtures.json) · [Javis replay](../benchmarks/cloud_quota_reference.cjs) · [Rust checks](../src/windows/tool_limits/cloud_tests.rs)

[Third-party fixture inputs](../benchmarks/third_party_quota_fixtures.json) · [Javis third-party replay](../benchmarks/third_party_quota_reference.cjs) · [Rust routing checks](../src/windows/tool_limits/third_party/tests.rs)

The checks used generated responses. Live account verification belongs to provider acceptance. Volcengine currently runs through Ark CLI profiles. A standalone signed Volcengine API connection and Ollama’s web session remain separate coverage gaps. [Provider acceptance](PARITY_CHECKLIST.md#11-remaining-tool-and-provider-matrix)



## Windows usage regression

I reran the 3,160-log Codex and Claude Code history benchmark using build f131fa3600385e8617f72047642f6c247ba019f3 and the pinned Tokscale scanner. The test ran on Windows build 26300 with a Ryzen 7 9800X3D. Account checks were idle during the run.

| Measurement | Result | Samples |
| --- | ---: | ---: |
| Cold usage ready | 3,471.5 ms median | 2 |
| Warm usage ready | 241.5 ms median | 2 |
| Live usage update | 1,962.5 ms median | 4 edits |
| Dashboard private memory | 141.0 MiB | 5-second interval |
| Hidden private memory | 141.5 MiB | 5-second interval |
| Hidden CPU | 19.8 CPU seconds per minute | 5-second interval, extrapolated |

[Raw Windows results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_cloud_quotas_legacy_rust_results.json) · [Benchmark runner](../benchmarks/windows_baseline.py)
