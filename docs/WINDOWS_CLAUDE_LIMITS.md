# Claude Code limits on Windows

Open **Limits** from the page menu. The Claude row shows the usage remaining in the five-hour and weekly windows and when each window resets. Hover over a meter to see its history.

The app has two sources for this and shows the newer reading: Claude Code’s own usage command and its status line.

## Ask Claude Code

With **Settings → AI Tool Limits → Claude → Ask Claude Code for its limits** on, the app runs the `/usage` command of the installed Claude Code at the interval under **Refresh**, also while the Limits page is closed. It needs no status line. A new profile with Claude Code starts with it on, and turning Claude on turns it on too. An earlier profile keeps only its status line until then.

- It needs Claude Code 2.1.178 or later, signed in with a subscription. With an older version, only the status line is read.
- Claude Code uses its own sign-in. The app doesn’t read its credentials file or its Keychain entry. When that sign-in has expired, **Sign in with Claude Code** appears under Claude in **AI Tool Limits**. It starts Claude Code’s own login, which opens the browser.
- The command starts no conversation and saves no session. It runs without tools, hooks, MCP servers and project settings, in an empty folder of the app.
- While the status line has a reading that is newer than the refresh interval, or than five minutes, Claude Code isn’t started.
- A check ends after 43 seconds at the latest, together with everything it started.
- A reading of the command goes into the quota history of the account that `.claude.json` names before and after it. When the two differ, it stays out. The app reads the account and organization IDs and the address there. The address is shown above the history and stays on this computer.
- The command says nothing about saved resets. They show up with a [claude.ai account](#add-a-claudeai-account).

The arguments and the text rules are those of the Claude CLI fallback in Javis v0.114.0. Javis also has a way for older versions, which types into an interactive session. I left that out. [Reference source](https://github.com/Javis603/token-monitor/blob/v0.114.0/src/shared/providers/claude/limits.js)

I tested this with generated usage text, a stand-in program and my own Claude Code sign-in.

## Add a claude.ai account

Under **Settings → AI Tool Limits → Claude**, choose **Add Claude account**, open Claude in the browser with the button and follow the steps there. The app needs the `sessionKey` cookie of claude.ai, which starts with `sk-ant-`. An API key or the token of Claude Code isn't accepted.

- The app asks claude.ai for the organizations of that sign-in, for the account and for the usage of each organization. Who the account is stays known for an hour. The prepaid balance is asked for every ten minutes, or once an hour while nothing was ever paid.
- It shows the five-hour and weekly windows, the week of Fable, usage credits, the prepaid balance and saved resets.
- Every organization has its own card, up to eight. Enter a name or an ID under **Organization** to see only that one. One that is only for the API is left out.
- When claude.ai gives the session a new key, the app keeps the new one.
- The key is encrypted for my Windows account and is sent only to claude.ai.
- An account that Claude Code also reports appears once, with what claude.ai says. For that, the app reads the account and organization IDs in `.claude.json`. They stay on this computer.

I tested this with made-up answers and with my own account, which showed its windows, plan and saved reset.

## Set up the Claude Code status line

Use the extracted Windows build. In Claude Code, set the existing `statusLine` setting to run the example command below. Replace the executable path with the location of your copy. If you already use a custom status line, forward the same input to the Token Monitor command from that script to keep your existing display. [Claude Code status line](https://code.claude.com/docs/en/statusline)

```json
{
  "statusLine": {
    "type": "command",
    "command": "C:/Tools/TokenMonitorRust/token-monitor-rust.exe --claude-statusline"
  }
}
```

For a path containing spaces, use `& 'C:/My Tools/token-monitor-rust.exe' --claude-statusline` in PowerShell or `"C:/My Tools/token-monitor-rust.exe" --claude-statusline` in Git Bash. Escape any double quotes when placing the command in JSON. [Claude Code on Windows](https://code.claude.com/docs/en/statusline#windows-configuration)

After Claude Code replies, open the Limits page or select **Refresh** to load the latest saved status line reading. While the page is open, the app also loads it at the interval under **Settings → AI Tool Limits → Refresh**. The capture time is when the command ran. Claude Code can reuse its last response’s data when it redraws the status line. The page hides percentages after the window resets or five minutes after capture. Claude Code provides subscription rate limits when the plan and CLI session support them.

If Claude Code sends a status line update without usable limits, the last reading for the same history profile stays with its original capture time. An update with only one window replaces the whole reading, because the missing window has no new value.

The command saves the two windows and the capture time in `token-monitor-rust-limits.json` in the active Claude Code config folder. Set `CLAUDE_CONFIG_DIR` to the same folder when starting both apps if you use a custom folder. Separate config folders have separate readings. Provider sign-in stays in Claude Code. [Optional profile history](WINDOWS_QUOTA_HISTORY.md) · [Parity checklist](PARITY_CHECKLIST.md#10-limits-and-subscriptions-for-the-first-two-tools)

## Windows replay

I sent the same generated percentages and reset times through the Rust status line command and the quota mapper from Javis v0.108.0. Both matched on the session and weekly readings. The replay calls the pinned reference mapper locally and uses its response fields for the comparison. [Reference source](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/providers/claude/limits.js)

| Window | Reference used | Windows remaining |
| --- | ---: | ---: |
| Five hours | 12% | 88% |
| Weekly | 34.5% | 65.5% |

I also checked the missing-file, weekly-only, passed-reset, stale, and empty states and read a separate profile’s output to verify isolation. The replay records the refresh-to-render times, window text, and executable checksum. It uses generated status line input. [Replay script](../benchmarks/windows_claude_limits.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_claude_limits_results.json)
