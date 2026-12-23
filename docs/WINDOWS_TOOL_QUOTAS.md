# Tool quotas on Windows

Open **Tool quotas** from the Windows page menu, choose a provider and select **Check quota**. For API providers, paste a key for that check. The app sends it to the listed provider over HTTPS, declines redirects and keeps the key off disk. For Antigravity and Muse, the check uses the signed-in CLI already installed on Windows. It uses the dedicated usage command and never takes a prompt.

The page shows the reported currency, allowance and reset time. A reading expires after five minutes or when the relevant quota window ends. These readings stay on the page. They are not sent to Android or included in account history.

Kimi Code and GLM Personal and Team now have direct key checks on the same page. [Kimi and GLM results](WINDOWS_CODING_PLAN_QUOTAS.md)

ClinePass shows the plan windows available to a pasted API key. [ClinePass results](WINDOWS_CLINEPASS_QUOTAS.md)

Zed, Command Code and Mistral Vibe accept a pasted dashboard session for one check. Zed shows token spend and edit predictions. Command Code shows rolling limits and separate monthly and purchased balances. Mistral Vibe shows the included console allowance. [Tool quotas issue](https://github.com/The-Minion-oOo/token-monitor-rust/issues/104)

MiMo API balance uses a regular key and shows the reported balance and frozen amount. MiMo Token Plan (CN) takes a separate plan key and shows credits used and the cycle end. [MiMo balance API](https://mimo.mi.com/docs/en-US/api/asset/balance-get) · [MiMo Token Plan API](https://mimo.mi.com/docs/en-US/api/asset/credits-get)

WorkBuddy Personal takes an access token for either CN or International and shows the combined credits of active packages. Desktop sign-in and enterprise allowances remain open. [WorkBuddy reference](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/workbuddy.md)

GitHub Copilot uses Copilot CLI 1.0.125 from PATH and a user token for one account quota request over standard streams. It shows premium requests, chat and completions when GitHub returns those allowances. Usage past an allowance fills the meter and shows the full percentage, such as 130% used, with the request count. The check starts no model session. [GitHub account quota API](https://docs.github.com/en/copilot/how-tos/copilot-sdk/features/usage-and-billing#account-quota-and-premium-interactions)

Kiro usage report imports the included plan credits from text you copy from an interactive `/usage` result. Windows processes the pasted report locally and displays the billing reset in UTC. Automatic refresh, bonus credits and overages remain open. [Kiro usage command](https://kiro.dev/docs/reference/slash-commands/#usage) · [Billing dates](https://kiro.dev/docs/billing/related-questions/)

Cursor legacy personal spend accepts the single `WorkosCursorSessionToken` cookie for one check. It verifies a legacy plan before showing individual on-demand spend, the cap and the billing reset. Team pools, unified plans and desktop sign-in remain open. [Legacy plans](https://docs.grok.com/build/agents-window/account/pricing/legacy-cursor-plans)

Devin organization uses the web Authorization value and organization ID from the same Usage & Limits request. It checks the selected organization for Daily and Weekly quota and extra usage balance where available. Live validation and saved sign-in remain open. [Devin reference](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/devin.md)

Grok Build credits uses the OAuth access token and user ID from the same Grok Build account for one billing check. The experimental check shows the reported allowance, reset and prepaid credits where available. Signed-in compatibility and alternate sign-in routes remain open. [Grok Build billing source](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-shell/src/extensions/billing.rs)

Qoder credits takes the request URL and Cookie from the same Qoder usage request. In the browser Network panel, copy the request URL and Cookie value for personal or team credits from the matching Qoder dashboard. Windows checks that single URL on `qoder.com` or `qoder.com.cn` and shows the allowance and its reset when returned. [Qoder reference](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/providers/qoder/limits.js)

## Background checks

A new profile starts with the tools the app finds on the computer: Codex and Claude Code by their session folders, Antigravity and Muse by their installed program. If none is there, only Codex starts on. While a tool is on, the app checks it at start and then at the interval under **Settings → AI Tool Limits → Refresh**.

| Tool | What a background check does |
| --- | --- |
| Codex | Asks the installed Codex for its account limits, with its own sign-in |
| Claude Code | Reads the status line file on this computer and sends nothing |
| Antigravity | Runs the `agy` usage command |
| Muse Code | Runs the `muse` usage command |

Each command uses the sign-in that tool already saved and the network proxy from Settings. Volcengine and Alibaba can also be checked this way but start off. Every other tool needs a pasted key, so it is only checked from this page.

A profile from an earlier version keeps the tools it had on. It gets no background requests, and Codex is still asked only while its page is open.

After a failed check the app waits 5 seconds and doubles the wait up to 5 minutes. **Refresh** skips that wait unless the service asked for fewer requests. The last reading stays until it is two intervals old, and at least 10 minutes. When a tool is signed out, its reading goes away and the app checks it again after **Refresh** or a restart.

The choices are saved in `limit-providers.json` in the app’s state folder.

## Checks in this build

| Provider | Connection | Reports |
| --- | --- | --- |
| OpenCode Go | Go API key | 5-hour, weekly and monthly usage when provided |
| Factory Droid | Factory API key | Standard and Droid Core windows, unlimited periods and prepaid balance where returned |
| DeepSeek | DeepSeek API key | Each currency balance and whether spending is available |
| MiniMax Token Plan | International Token Plan key | 5-hour and weekly general coding quota |
| Antigravity | Native `agy.exe` 1.5.22 or later | Available CLI quota pools |
| Muse Code | Native `muse.exe` 1.4.13 or later | Session and weekly allowance |

[OpenCode Go usage](https://opencode.ai/docs/console/go/#usage) · [Factory organization API](https://docs.factory.com/api-reference/organization) · [DeepSeek balance API](https://api-docs.deepseek.com/api/get-user-balance/) · [MiniMax Token Plan](https://platform.minimax.io/subscribe/token-plan) · [Antigravity CLI](https://antigravity.google/docs/cli/reference/) · [Muse reference](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/providers/muse/limits.js)

## Account work still open

All 21 provider IDs have isolated fixtures. Live accounts and additional sign-in methods still need checks. Qoder’s saved dashboard sign-in and plan-label lookup remain open. [Issue #104](https://github.com/The-Minion-oOo/token-monitor-rust/issues/104) · [Reference catalog](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/limits/providers.js)

The reference also has OpenCode Zen, regional MiniMax and web Muse account routes. Antigravity’s Windows IDE path still needs a separate comparison. [Reference provider notes](https://github.com/Javis603/token-monitor/tree/v0.108.0/docs/providers)

## Fixture replay

I passed the same six synthetic account responses to the Rust readers and the pinned Javis v0.108.0 readers. The Antigravity replay returns recorded output from a fake process. The API replay uses recorded responses without sending requests or loading real credentials.

| Fixture | Rust | Javis v0.108.0 |
| --- | --- | --- |
| OpenCode Go | 30%, 100%, 50% | 30%, 100%, 50% |
| Factory Droid | Standard 20%, 40%, unlimited; Droid Core 10%, 15%, 25%; USD 12.34 | Standard 20%, 40%, 0%; Core 10%, 15%, 25%; USD 12.34 |
| DeepSeek | USD 10.123456789012345678 and CNY 12.3400 | CNY 12.34 |
| MiniMax | 25%, 40% | 25%, 40% |
| Antigravity | 75%, 50% | 75%, 50% |
| Muse | 35%, 55% | 35%, 55% |

Factory supplies an explicit unlimited flag. Its uncapped monthly row uses a zero percentage on the wire. DeepSeek supplies separate balances as decimal strings. Rust keeps both strings, including their decimal places. The pinned reader selects one funded row. [Fixture inputs](../benchmarks/tool_quota_fixtures.json) · [Javis replay](../benchmarks/tool_quota_reference.cjs) · [Rust checks](../src/windows/tool_limits/tests.rs)

Run the reference replay with Node against v0.108.0 and its locked `undici` dependency available. The Rust checks run with `cargo test --locked tool_limits` on Windows.



## Windows usage regression

I reran the large history benchmark using build 32fe898e136f6f4704c4e48eb9095a345862a1dd and the pinned Tokscale scanner on Windows build 26300 with a Ryzen 7 9800X3D. The workload used 3,160 synthetic Codex and Claude Code logs. These timings measure Windows usage collection with no account checks running.

| Measurement | Result | Samples |
| --- | ---: | ---: |
| Cold usage ready | 3,499.5 ms median | 2 |
| Warm usage ready | 225.5 ms median | 2 |
| Live usage update | 1,943.5 ms median | 4 edits |
| Dashboard private memory | 142.5 MiB | 5-second interval |
| Hidden private memory | 142.6 MiB | 5-second interval |
| Hidden CPU | 26.0 CPU seconds per minute | 5-second interval, extrapolated |

The release-mode fixture timing parsed 10,000 batches of the six quota responses in 116.542 ms and produced 180,000 rows in one run. It measures local parsing only. [Raw Windows results](../benchmarks/windows_tool_quotas_legacy_rust_results.json) · [Windows runner](../benchmarks/windows_baseline.py)
