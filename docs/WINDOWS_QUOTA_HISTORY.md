# Account and quota history on Windows

Hover over a meter on the **Limits** page, or over a quota in an Edge Dock card, to see its history. The line shows what was left over time. When the window has a reset time, a second line shows even use until then. The bars show how much of the quota each of the last 14 days used. A change between two days belongs to neither, so a day without two readings has no bar. A balance has the same card in its currency. A top-up starts a new line and doesn’t count as used. Reopening the page or refreshing an identical reading keeps one sample.

**Settings → Window → Edge Dock → Items & indicators → Quota history** opens the history in the dock on hover, on click or never.

Codex history follows the signed-in ChatGPT user and workspace. Token Monitor checks both values before and after reading the quotas. A Codex App Server that gives no user ID, such as the one of Codex 0.164, is told apart by the address of the account. Without a workspace, live meters still work and the app leaves the reading out of history. Signing in or switching accounts still happens through Codex. [Codex App Server account identity](https://github.com/openai/codex/blob/main/codex-rs/app-server/README.md#account-identity)

Claude Code reports quota windows without an account identifier, so the app takes the account from `.claude.json`. Each account has its own history. To give a config folder a history under a name of its own, use a separate Claude Code config folder for each account and add `--claude-history-profile personal` to that profile’s status line command. Replace `personal` with a label made of up to 32 letters, digits, hyphens, or underscores. The app groups the reading by config folder and the label supplied at capture. Using the same folder and label for different sign-ins puts their readings in the same history. [Claude Code status line setup](WINDOWS_CLAUDE_LIMITS.md#set-up-the-claude-code-status-line)

Providers other than Codex and Claude Code get a history while the app checks them in the background. It is kept in `limit-history.json`, separately for each saved account. A replaced credential goes on with the history of its account, so I add another account for another person’s key. When a provider has named the account before and doesn’t this time, the reading isn’t saved. A sign-in on this computer can change without notice. It gets a history only when the provider names its account.

Quota history stays in the Windows app profile, as window readings and balances with their timestamps. It has no names or credentials. In `limit-history.json` the accounts and windows are under keys made with a random secret of the profile, which is encrypted for the current Windows user. Without it nobody can check a guess of an account against the file, and a copy on another computer or for another Windows user can’t be used. The app leaves a file it can’t use alone when it starts. With the next reading it keeps a damaged file as `limit-history.unreadable-1.json` and starts a new one. When Windows can’t open the secret, the app saves no reading and tries again with the next one. **Settings → AI Tool Limits** says so until it works again. It only starts a new file once the old one hasn’t changed for 14 days, because the charts go back no further. Removing an account in Settings deletes its readings. The app drops readings older than 180 days when it starts and with each new one. After more than 14 days without a reading it waits until it has run or read something at two times that are at least a day apart, so a computer clock that is wrong once deletes nothing. The file keeps those times, so this also works for a tool I no longer use and when I open the app rarely.

The Codex and Claude Code files are older and have no secret. Their keys are plain SHA-256 hashes of the user or address and the workspace ID, of the account and organization IDs of Claude Code, or of the config folder and the label. Whoever already knows those can recognize them there. The app also drops their readings older than 180 days when it starts and with each new one. It leaves a file it can’t read alone. Every file keeps each reading of the last six hours. Of older ones it keeps those that show what each day used and one for every two hours, and after 14 days one a day. Each file has up to 512 entries per account and 64 accounts. A new account then takes the place of the one that was read the longest ago.

## Windows replay

I used generated App Server replies and status line input to check 12 Windows transitions. Codex accounts with the same email stayed separate when the user or workspace ID differed. The replay checked a changed workspace during refresh and a response without an identity. Both showed live values and had no history row. Switching between two Claude Code capture profiles kept their samples separate. On restart, each tool reopened the previous history without adding a duplicate.

| Check | History samples shown |
| --- | ---: |
| Codex first workspace | 1 |
| Same Codex user in another workspace | 1 |
| Returning to the first workspace after a new reading | 2 |
| Reopening that workspace after restart | 2 |
| Claude Code personal profile after two different readings | 2 |
| Claude Code work profile | 1 |

Javis’s reference also saves quota observations by account and shows a 14-day view. This Windows step implements local sample history. The replay records renderer timings and the executable checksum. [Javis quota history](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/limits-history.md) · [Replay script](../benchmarks/windows_quota_history.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_quota_history_results.json)
