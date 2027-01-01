# Tool quotas on Windows

Open **Limits** from the Windows page menu to see every provider that is turned on, with its windows, balances and reset times. The same readings appear on Home, on the Dashboard, in the tray, in the bubble and in the Edge Dock. The Hub sends them to the Android app, without the keys and credentials. I haven’t checked them on a phone yet.

A limit that counts credits, tokens or money shows the amount on the right below its bar, such as `380/500` or `$57.42 / $80.00`. It follows **Bars show**. Credits and spend with a cap have their amount at the top instead of a percentage. Beside the name stands the plan when the provider’s answer names it. Several accounts of a provider go by the names from Settings, or else by the address or workspace from that answer. This name stays on this computer.

A new profile starts with the providers of the tools that have data on this computer. Their rows ask for a sign-in or key until I add one.

To add a provider, open **Settings → AI Tool Limits**. Turn it on, open its row and choose **Add account**. Paste the key or credential, give the account a name if you like, and select **Save**. The app sends it to the provider’s own host over HTTPS and declines redirects. A saved credential is never shown again. Its menu can rename the account, replace the credential or remove it, and **Remove account** asks first. Drag a provider, or move it with the arrow keys, to change the order.

For Antigravity, Grok and Muse, the check uses the signed-in CLI already installed on Windows. It uses the dedicated usage command and never takes a prompt. When the weekly quota of Antigravity is spent, its 5-hour quota is blocked too. That row shows 0% left with its own reset time.

**Bars show** chooses between what is left and what is used. A bar moves to its new length after a reading, unless animations are off. The Limits page says “left” or “used” beside each percentage, and Home and the Dashboard say it in their heading. Hover over a meter on the Limits page to see what was left over time and how much each of the last 14 days used. On Home and the Dashboard, point at an account to see a tick on each meter: that is where an even pace would be now. It needs a reset time and a window whose length is known, such as 5 hours or a week. [Saved history](WINDOWS_QUOTA_HISTORY.md)

Kimi Code and GLM Personal and Team have direct key checks too. [Kimi and GLM results](WINDOWS_CODING_PLAN_QUOTAS.md)

ClinePass shows the plan windows available to a pasted API key. Turn on **Read credit balance and spending** for a saved Cline account if you also want its credit balance and paid usage. Z.ai and GLM keys have **Check cash balance**, and New API and Sub2API accounts have **Fetch spending history**. These switches start off, because each one sends more requests to the same service. [ClinePass results](WINDOWS_CLINEPASS_QUOTAS.md)

Zed, Command Code and Mistral Vibe accept a pasted dashboard session. Zed shows token spend and edit predictions. Command Code shows rolling limits and separate monthly and purchased balances. Mistral Vibe shows the included console allowance. [Tool quotas issue](https://github.com/The-Minion-oOo/token-monitor-rust/issues/104)

MiMo API balance uses a regular key and shows the reported balance and frozen amount. MiMo Token Plan (CN) takes a separate plan key and shows credits used and the cycle end. MiMo console takes the Cookie of a signed-in console page on `mimo.mi.com` and shows the plan, the balance and what was spent. A Cookie saved before the console moved there is not sent. Its account asks for a new one. [MiMo balance API](https://mimo.mi.com/docs/en-US/api/asset/balance-get) · [MiMo Token Plan API](https://mimo.mi.com/docs/en-US/api/asset/credits-get)

The **Spend** row below a balance has today and this month. Its info mark opens the week and all time. DeepSeek gives only what is left, and Z.ai and the MiMo console give only totals, so the app adds up the days itself from one check to the next. A top-up doesn’t count as spend, and what was used between two checks counts for the day of the second one. DeepSeek and Z.ai say since when the total counts. The amounts are kept with the quota history on this computer. A Hub gets them only after I turn on [Spend from balances](WINDOWS_SAVED_HUBS.md#share-local-usage) for it. An API key of Z.ai or BigModel without a GLM plan shows only its balance. For these amounts the app sends more requests with the saved key, always to the host that already has it: one for the balance of Z.ai or BigModel, up to three to a New API server and two to a Sub2API server. What is left at Z.ai and BigModel goes to a Hub with the limits, as with the other balances. Rows such as **Key spend today** and **On-demand spend** count what was used. Another computer on the Hub now shows them as spent too, and no longer as money that is left.

WorkBuddy takes an access token for either CN or International and shows the combined credits of its packages. A used-up package counts until it expires, so the meter doesn’t drop when a small reward runs out. An expiry date without a time counts until the end of that day in China, where Javis lets it end at 08:00. For an enterprise account, enter the enterprise ID and user ID as `enterprise/user` to see that member’s allowance. [WorkBuddy reference](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/workbuddy.md)

With several WorkBuddy accounts, **Show quota total** in its row adds their credits up. The total stands above the accounts on the Limits page and takes their place on Home. It is off by default, and it appears only when every account has a reading with a limit and all of them are in the same region.

GitHub Copilot uses Copilot CLI 1.0.125 from PATH and a user token for one account quota request over standard streams. It shows premium requests, chat and completions when GitHub returns those allowances. Usage past an allowance fills the meter and shows the full percentage, such as 130% used, with the request count. The check starts no model session. [GitHub account quota API](https://docs.github.com/en/copilot/how-tos/copilot-sdk/features/usage-and-billing#account-quota-and-premium-interactions)

Kiro usage report imports the included plan credits from text you copy from an interactive `/usage` result. The app reads the pasted report on this computer and displays the billing reset in UTC. With **Use its sign-in on this computer** on and its CLI installed, the app runs that command itself. Bonus credits have a row of their own, which says when they expire. Overages remain open. [Kiro usage command](https://kiro.dev/docs/reference/slash-commands/#usage) · [Billing dates](https://kiro.dev/docs/billing/related-questions/)

Cursor accepts the single `WorkosCursorSessionToken` cookie. A plan with one included pool shows that pool and the prepaid balance. An older plan shows its requests or its Cursor and other models, Grok Bot, the team pool and on-demand spend. Without a saved cookie the app uses the session of the Cursor app while that is plain text. A saved cookie can also sync usage, with a switch of its own. A cookie from the browser can’t be renewed by the app. When it ends, the row asks for a new one. Javis renews only the token from its own browser sign-in, which this app doesn’t have. [Cursor renewal](https://github.com/Javis603/token-monitor/blob/v0.114.0/src/electron/providers/cursor/browserSession.js) · [Cursor usage](WINDOWS_CURSOR_EXPORTS.md#sync-with-cursor) · [Legacy plans](https://docs.grok.com/build/agents-window/account/pricing/legacy-cursor-plans)

Devin organization uses the web Authorization value with the organization’s ID, its name or the address of one of its pages. It shows the plan, Daily and Weekly quota and extra usage balance where available. Live validation remains open. [Devin reference](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/devin.md)

OpenCode console takes the `__Host-console_session` cookie and shows the Go windows and prepaid balance of one workspace. Without a workspace ID it uses the first one in the account. A saved OpenCode Go key and a console session stay two accounts until you say in the menu of one that it is the **Same account as** the other. Then they show as one account, with the windows of the key and the balance of the session. When one of them can’t be read, the other stands in, and the settings show the state of each. **Separate the accounts** undoes it. Joining sends nothing, and removing or replacing one credential leaves the other alone. [OpenCode reference](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/providers/opencode/console.js)

**Use local DB fallback** in the OpenCode row is off by default. With it on, and no reading from opencode.ai, the app adds up what the OpenCode Go answers in this computer’s `opencode.db` cost and measures them against the plan’s limits: $12 in five hours, $30 a week and $60 a month. The row says **Local**. It is an estimate, because it knows nothing about your other devices. It sends nothing. The app doesn’t estimate when opencode.ai says there is no plan, when OpenCode is signed in through its Console, or when more than one OpenCode credential is checked, also for a joined account.

Grok Build credits uses the OAuth access token and user ID from the same Grok Build account for its billing check. The experimental check shows the reported allowance, reset and prepaid credits where available. Signed-in compatibility and alternate sign-in routes remain open. [Grok Build billing source](https://github.com/xai-org/grok-build/blob/2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8/crates/codegen/xai-grok-shell/src/extensions/billing.rs)

Qoder credits takes the request URL and Cookie from the same Qoder usage request. In the browser Network panel, copy the request URL and Cookie value for personal or team credits from the matching Qoder dashboard. Windows checks that single URL on `qoder.com` or `qoder.com.cn` and shows the allowance and its reset when returned. I don’t know which cookies Qoder, Trae CN and OpenDesign need. For these three every pasted cookie is saved and sent, and the form says so. [Qoder reference](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/providers/qoder/limits.js)

Muse has two products with separate allowances. Muse Code is read through its command. For Muse on `muse.ai`, sign in there, open its settings with the browser’s Network panel open, copy the Cookie value from the request headers and save it as an account. The app shows the weekly allowance, the plan and any balance you bought. It sends the Cookie only to the page on `muse.ai` and loads the page’s public scripts without it. Those name the request that returns the allowance, and that name changes with each release of the site. I don’t know which of the cookies the site needs, so all of them are saved and sent, and the form says so. I checked this against Javis’s reader with generated answers, not with a real account. [Muse reference](https://github.com/Javis603/token-monitor/blob/v0.114.0/src/shared/providers/muse/webLimits.js)

## Background checks

A new profile starts with the tools the app finds on the computer: Codex and Claude Code by their session folders, Antigravity, Grok and Muse by their installed program. If none is there, only Codex starts on. While a tool is on, the app checks it at start and then at the interval under **Settings → AI Tool Limits → Refresh**.

| Tool | What a background check does |
| --- | --- |
| Codex | Asks the installed Codex for its account limits, with its own sign-in |
| Claude Code | Runs the `claude` usage command, unless the status line file on this computer has a recent reading. [How it is asked](WINDOWS_CLAUDE_LIMITS.md#ask-claude-code) |
| Antigravity | Runs the `agy` usage command, and `agy login --status` where the installed version has it, to tell one Google account from another |
| Grok | Runs the `grok` usage command, unless a credential for Grok Build credits is saved. It reads `auth.json` in Grok’s folder before and after to see that the account didn’t change |
| Muse Code | Runs the `muse` usage command, also when an account of `muse.ai` is saved |
| Kiro | Runs `kiro-cli chat --no-interactive /usage`. It always names the engine, because the newest one sends `/usage` to the model as a question, which costs credits. If that engine only gives a summary, the app asks the earlier one. Each run ends after 20 seconds at the latest, with everything it started |

Each command uses the sign-in that tool already saved and the network proxy from Settings. It gets the variables for its home, programs, certificates and proxy and those with its own name, so it doesn’t see another provider’s key. Kiro, Volcengine and Alibaba can also be checked this way but start off.

The other tools need a saved credential or a sign-in that is already on this computer. They all start off, and nothing below is read for a tool that is off.

Kiro, Cursor and MiniMax Code have the switch **Use its sign-in on this computer** in their settings. Turning the tool on turns it on too. In a profile from an earlier version, where the tool was on for a pasted report or a saved credential, it stays off until I turn it on.

| Tool | What is read on this computer without a saved credential |
| --- | --- |
| OpenCode Go | `TOKEN_MONITOR_OPENCODE_API_KEY`, `OPENCODE_AUTH_CONTENT`, the Go key or Console sign-in in OpenCode 2.x’s `opencode.db` (or the file `OPENCODE_DB` names), or the Go key in `auth.json` |
| Cline | `CLINE_API_KEY`, `CLINEPASS_API_KEY`, or the sign-in in Cline’s `providers.json` |
| Factory Droid | `FACTORY_API_KEY`, also from `~/.factory/.env` |
| Hermes | The Nous Portal sign-in in the `auth.json` of Hermes Agent’s folder, or the copy its profiles share. **Run hermes auth add nous** appears when there is none, and **Open Hermes** when Hermes has to renew it |
| Cursor | The session of the Cursor app in its `state.vscdb`, while Cursor keeps it as plain text |
| MiniMax Code | The access token in `auth.json` in the folder of MiniMax Code or of one of its profiles, for MiniMax Global and China. It shows the credits and the windows of the plan. **Open MiniMax Code** appears when MiniMax Code has to renew it |
| WorkBuddy | The session file of the CN or International desktop app while its token is not sealed |
| DeepSeek, Kimi Code, OpenRouter, Ollama, Vercel, Z.ai / GLM, GLM Team, MiniMax, GitHub Copilot | The API key variables Javis’s app reads |

These files are only read, and only from a drive of this computer without a link on the way. The app never renews or changes another app’s token. A Z.ai or MiniMax key goes to one region: Global unless its region variable says China.

I left out some sign-ins that Javis’s app also finds, because the app doesn’t open the protected or cookie store of another program:

| Tool | Where its sign-in is | What to do instead |
| --- | --- | --- |
| Cursor, when it encrypts its token | `state.vscdb`, encrypted by Cursor with a key in the Keychain or of the system | Save the Cookie of cursor.com |
| ZCode | `credentials.json` in ZCode’s folder, encrypted by ZCode. An older plain copy in `config.json` can belong to an account that isn’t signed in any more | Save a GLM API key |
| Manus | The cookie store of the Manus app | Save the session ID of the website |
| MiMo | The cookie store of the MiMo app. Its cookies open the whole Xiaomi account, not only MiMo | Save the Cookie of the MiMo console |

A saved credential takes the place of those sign-ins, and a tool can have several saved accounts. Each one is encrypted for the current Windows user in `limit-credentials.json` and tied to its check, its account and the host it is sent to, so a value copied to another entry doesn’t open. A saved account that this Windows user can’t open is moved to its own file beside it when the next one is saved. Each account has a random ID that stays when its credential is replaced. Removing an account or replacing its credential also takes the old one out of those files. If one is too damaged to check, the app says so.

A profile from an earlier version keeps the tools it had on. It gets no background requests until I turn a provider on. Codex is still asked only while the Limits page is open. When that page is the first view, a start asks nothing until I choose the page or **Refresh**. Turning Codex on in Settings starts its background check too.

When Codex has saved resets, their line says when the next ones expire, such as **Expires 3d 0h · 12d 0h**. Hover over it for the date of each. The dates come from the same answer as the count, so nothing more is requested. They stay on this computer, and a Hub still gets only the count. If another device sends dates, the page shows those too.

A provider that is off here says **Readings available** in the settings when another device on the Hub reads it. Hover over it for the names of the devices, and turn the provider on to see the readings. Under **Visible usage items**, a hidden item that the provider doesn’t report at the moment says so, and one button shows all items again. When every provider is off, Limits leaves the page menu, and it comes back in its place with the first one I turn on. A MiMo token plan that ran out is shown as **Expired** on this computer.

Each account on the Limits page has its own refresh button after the time of its reading. It shows when you point at the account, and it asks for that account only. A failure is named beside it for four seconds: **Refresh failed**, or **Cooling down, try later** when the provider asked for fewer requests. Nothing is sent to that provider then. An account of another device has no button, because only that device can ask for it.

After a failed check the app waits 5 seconds and doubles the wait up to 5 minutes. After six failures in a row it also waits for the chosen interval. A tool that is signed out is asked again at every interval, so its limits come back after a sign-in in a terminal. For the active Codex account the app also looks each minute whether `auth.json` was written, without reading it. A credential that the service refuses waits one interval, then two, and so on up to 32. The app looks each minute whether a refused sign-in on this computer changed, and sends a new one right away. **Refresh** skips these waits unless the service asked for fewer requests. When the answer says how long to wait, nothing is sent to that server until then, for up to an hour. Turning the tool off and on or changing its credential doesn’t end a wait. The last reading stays until it is two intervals old, and at least 10 minutes. When a tool is signed out, its reading goes away until the next successful check.

Before a credential is saved, the app asks the provider with it once. One that the provider refuses isn’t saved. When the provider can’t be reached or asks for fewer requests, I can choose **Save anyway**.

**Account actions** beside a saved account pauses it. A paused account isn’t checked, shown or shared, and keeps its credential and history until I resume it. When every account of a tool is paused, a sign-in on this computer doesn’t take their place. With several accounts, drag one by its grip or use the arrow keys to change their order. Unlike in Javis’s app, that order stays on this computer. It comes before the order of the paired Hub, and accounts of other computers follow.

When a tool has several accounts, the tray, the bubble and the Edge Dock show the one with the least left, as in Javis’s app. The Edge Dock card says how many there are.

The choices are saved in `limit-providers.json` in the app’s state folder. If that fails, the switch goes back and Settings says why.

## Several Antigravity accounts

**Settings → AI Tool Limits → Antigravity** can hold several Google accounts for the installed `agy`. **Add account** starts the CLI’s own sign-in, which opens Google’s page in the browser. The app shows a link only when it leads to that page of Google. Each account gets a folder of its own on this computer, and `agy` signs in and renews the login there by itself.

The Limits page, the Edge Dock card and the tray menu then list every account. **Switch** puts the login of one account where the CLI has its own, and keeps the one that was there in the list. If the CLI changed its login in the meantime, nothing is replaced. Removing an account deletes its copy from the app, and the login that the CLI uses stays.

Until an account is added, the app only asks the CLI, as before, and doesn’t open its login. After that it reads the login to know whose it is. It never leaves this computer and isn’t sent to a Hub. I checked this with a stand-in for `agy`, not yet with real accounts.

## Checks in this build

| Provider | Connection | Reports |
| --- | --- | --- |
| OpenCode Go | Go API key | 5-hour, weekly and monthly usage when provided |
| Factory Droid | Factory API key | Standard and Droid Core windows, unlimited periods and prepaid balance where returned |
| DeepSeek | DeepSeek API key | Each currency balance and whether spending is available |
| MiniMax Token Plan | International or China Token Plan key | 5-hour and weekly general coding quota |
| MiniMax API balance | International or China API key | What is left to spend, with vouchers |
| Antigravity | Native `agy.exe` 1.5.22 or later | Available CLI quota pools |
| Grok CLI | Native `grok.exe` 2.0 or later, signed in with its newer account | Weekly or monthly allowance and the plan |
| Hermes Agent | Its own Nous Portal sign-in. No credential can be pasted | Daily, weekly and monthly limits with top-up credits, or the monthly credits and what is left to spend |
| Muse Code | Native `muse.exe` 1.4.13 or later | Session and weekly allowance |
| Muse web | Cookie of `muse.ai` | Weekly allowance, plan and bought balance |

[OpenCode Go usage](https://opencode.ai/docs/console/go/#usage) · [Factory organization API](https://docs.factory.com/api-reference/organization) · [DeepSeek balance API](https://api-docs.deepseek.com/api/get-user-balance/) · [MiniMax Token Plan](https://platform.minimax.io/subscribe/token-plan) · [Antigravity CLI](https://antigravity.google/docs/cli/reference/) · [Muse reference](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/providers/muse/limits.js)

## Account work still open

All provider IDs have isolated fixtures. Live accounts and additional sign-in methods still need checks. Qoder’s saved dashboard sign-in and plan-label lookup remain open. The Claude Code row has no plan. Javis’s app reads it from Claude Code’s sign-in, and the status line I use doesn’t have it. Codex names its plan in the same reading as its limits. [Issue #104](https://github.com/The-Minion-oOo/token-monitor-rust/issues/104) · [Reference catalog](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/limits/providers.js)

The reference also has an older OpenCode page. Antigravity’s Windows IDE path still needs a separate comparison. [Reference provider notes](https://github.com/Javis603/token-monitor/tree/v0.108.0/docs/providers)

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

The release-mode fixture timing parsed 10,000 batches of the six quota responses in 116.542 ms and produced 180,000 rows in one run. It measures local parsing only. [Raw Windows results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_tool_quotas_legacy_rust_results.json) · [Windows runner](../benchmarks/windows_baseline.py)
