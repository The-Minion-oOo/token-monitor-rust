# Web and desktop quotas on Windows

Turn on a provider under **Settings → AI Tool Limits** and add an account with a session from its website. The app sends it to the provider’s own host only and declines redirects. The saved session is encrypted for the current Windows user. [Add a provider](WINDOWS_TOOL_QUOTAS.md)

| Connection | Account input | Reports |
| --- | --- | --- |
| Hark | `__Secure-hark.session_token` for hark.com | Daily and monthly tokens, available per-feature limits and top-up spend |
| Manus | `session_id` from the Manus session | Refresh and monthly credits, plus the spendable balance |
| Trae CN IDE | Explicit IDE access token | Credits used across the returned entitlement packs |
| Trae CN dashboard | Cookie from the Trae CN dashboard token request | Credits used, total and remaining from the dashboard summary |
| StepFun | `Oasis-Token` and `Oasis-Webid` from the same session | Five-hour and weekly limits, or the credit allowance |
| Notion AI | `token_v2` and the intended workspace ID | Personal allowance for the workspace verified by the session |
| OpenDesign | Cookie for the OpenDesign API host | Quota for the current workspace returned by that session |
| Gemini app | Cookie from gemini.google.com/usage, and the N of `/u/N` for one of several Google accounts | Five-hour and weekly limits |
| Kimi web | Access token or `kimi-auth` Cookie from the Kimi Code console | Five-hour and weekly usage, and the shared month with its split between Kimi and Code |
| DeepSeek web tools | Authorization value from the DeepSeek platform | What web search and fetch cost this month |
| Ollama web | Ollama session Cookie | Legacy meters or monthly included usage, plus the separate credit wallet |
| Alibaba Personal | Native `bl.exe` signed in to Model Studio | Token Plan usage from the active CLI profile, China or International, plus a separate Coding Plan check |
| Alibaba Team | Active profile in native Bailian CLI 2.22.0 or later | Combined credits across current Token Plan seats |
| TypeSafe billing report | Pasted billing and optional hourly usage responses from the selected TypeSafe organization | USD credit balance, reported spend, and optional token totals and estimated month cost |

The Bailian commands are `bl usage token-plan --output json` and `bl usage coding-plan --output json`. The China and International entries send the site and region for the selected console. Sign in with a matching Bailian console profile. The web checks use the session supplied for that check. [Bailian usage commands](https://docs.modelstudio.console.alibabacloud.com/en/model-studio/cli/usage-quota) · [Notion credit guidance](https://www.notion.com/help/manage-your-ai-credits) · [Reference provider notes](https://github.com/Javis603/token-monitor/tree/v0.108.0/docs/providers)

A StepFun session has a part that ends after half an hour and one that renews it for about 30 days. With **Renew expired sign-ins** on for that account, the app asks for a new one when StepFun refuses the first part, and reads the limits again. The switch starts off. If that works, it saves the renewed session.

Renewed credentials are encrypted in `limit-renewals.json` beside the saved ones. Two copies of the app take turns, and the second one uses what the first one renewed. Saving a new credential or removing the account forgets the renewed one.

For the Gemini app, open [gemini.google.com/usage](https://gemini.google.com/usage), reload it with the browser’s Network panel open, and copy the Cookie from the `usage` request. Without an account number, the check starts with the browser’s default Google account and tries the next three until one can see its limits. That Cookie signs in to the whole Google account, so save it only on a computer you trust. The Rust test uses generated replies. I haven’t checked it with a real account.

For Kimi, open the [Kimi Code console](https://www.kimi.com/code/console) with the browser’s Network panel open and copy the `kimi-auth` Cookie or the Authorization value from a request to `www.kimi.com`. For DeepSeek, copy the Authorization value from a request on the [usage page](https://platform.deepseek.com/usage). A DeepSeek API key doesn’t work there. In Javis’s app these sessions add to the account of the API key. Here each one is an account of its own beside the key, so its limits stay visible when the key has none. As in Javis’s app, the DeepSeek platform is asked once an hour at most, and **Refresh** asks it earlier.

I tested both with generated answers in the shape Javis v0.114.0 reads. The Kimi check gives 25% for five hours and for the week, and fills a window from the plan when the console leaves it out. Neither check has run against the real sites. Javis’s app names itself Chrome in the Kimi request because it found that the console refuses other programs. Token Monitor says who it is, so Kimi may refuse it.

## Fixture replay

I ran Rust and the pinned Javis v0.108.0 readers against generated account responses. The checks verify the destination, credential type, selected workspace, resets and quota units. No real accounts were used.

| Fixture | Reported result in Rust and Javis |
| --- | --- |
| Hark | 25% daily, 20% monthly, 20% messages and USD 1.75 top-up spend |
| Manus | 70% daily, 40% monthly and 800 available credits |
| Trae CN | 15% used across two credit packs |
| StepFun | 25% five-hour and 50% weekly, plus a separate credit-plan fixture at 25% |
| Notion AI | 25% Standard and 50% Select for the confirmed workspace |
| OpenDesign | 30% five-hour and 60% weekly for the returned workspace |
| Ollama web | 25% session and 60% weekly in the legacy example. The monthly example shows 12.5%, USD 12.34 in the wallet and USD 2.50 spent. |
| Alibaba Token Plan | 25% five-hour and 50% weekly |

The Alibaba Coding Plan test uses the documented Bailian CLI output shape. It returns 25%, 50% and 25% in the generated five-hour, weekly and monthly windows. The Token Plan fixture also runs through Javis’s Personal reader. [Bailian Coding Plan output](https://github.com/modelstudioai/cli/blob/v2.8.0/packages/commands/src/commands/usage/coding-plan.ts) · [Fixture inputs](../benchmarks/web_quota_fixtures.json) · [Reference replay](../benchmarks/web_quota_reference.cjs) · [Rust checks](../src/windows/tool_limits/web/tests.rs)

For Alibaba Team, select the Team profile in Bailian CLI before checking Windows quotas. Windows reads that profile once and checks every page with `bl token-plan list-seats`. The two-page fixture reports 700 of 1,000 credits used and 300 remaining in Rust and Javis. Seats with different current credit cycles share a combined total without a single reset date. [Alibaba seat details](https://help.aliyun.com/en/model-studio/get-subscription-seat-details) · [Fixture inputs](../benchmarks/bailian_team_quota_fixtures.json) · [Reference replay](../benchmarks/bailian_team_quota_reference.cjs)

For **Trae CN dashboard**, copy the Cookie from the `GetUserToken` request on the Trae CN usage page. Windows uses it for the token exchange and the credits request on `api.trae.cn`. The generated dashboard response gives 2,455.51 of 15,800 credits used and 13,344.49 remaining in both Rust and Javis. [Trae billing guide](https://docs.trae.cn/ide_plans-and-billing) · [Fixture inputs](../benchmarks/trae_browser_quota_fixtures.json) · [Reference replay](../benchmarks/trae_browser_quota_reference.cjs)

For TypeSafe, select the organization in the console and copy the billing response from `/api/billing/overview` in the browser Network panel. Paste the response into **TypeSafe billing report**. Windows imports the balance and reported spend locally. The generated USD 4.98 balance matches Javis. [TypeSafe billing guidance](https://help.typesafe.ai/articles/5505198974-what-s-a-402-error-and-how-can-i-add-more-credits) · [Fixture inputs](../benchmarks/typesafe_billing_fixtures.json) · [Reference replay](../benchmarks/typesafe_billing_reference.cjs)

To include tokens, paste the JSON from `/api/usage?granularity=hour` for the same organization into **TypeSafe hourly usage JSON (optional)** before importing. Limits shows Today and Month tokens and keeps the estimated month cost separate from reported billing spend. The estimate uses the Javis v0.114.0 fallback rate of USD 0.042 per million input tokens and zero for output. The hourly report and its new summary stay on this computer. A billing-only import clears the previous token summary.

## Account work still open

Live account verification remains open for every connection. TypeSafe automatic billing checks, Alibaba Team console-only sign-in, desktop session discovery and session renewal remain open. [Issue #108](https://github.com/The-Minion-oOo/token-monitor-rust/issues/108) · [TypeSafe reference notes](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/typesafe.md)


## Windows usage regression

I reran the 3,160-log Codex and Claude Code workload using build a44aa5a9571e3ce86935bbb0a31058484fe59417 and the pinned Tokscale scanner. The machine used Windows build 26300 and a Ryzen 7 9800X3D. Quota checks were idle during the run.

| Measurement | Result | Samples |
| --- | ---: | ---: |
| Cold usage ready | 3,435.5 ms median | 2 |
| Warm usage ready | 233.5 ms median | 2 |
| Live usage update | 1,944 ms median | 4 edits |
| Dashboard private memory | 141.3 MiB | 5-second interval |
| Hidden private memory | 141.8 MiB | 5-second interval |
| Hidden CPU | 20.2 CPU seconds per minute | 5-second interval, extrapolated |

[Raw Windows benchmark](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_web_quotas_legacy_rust_results.json) · [Benchmark runner](../benchmarks/windows_baseline.py)
