# Claude Code limits on Windows

Open **Home → Claude Code limits** or **Settings → AI Tool Limits → Open Claude Code limits**. The page shows the usage remaining in the five-hour and weekly windows and when each window resets. Hover over a countdown to see the local reset time.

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

After Claude Code replies, open the limits page or select **Refresh** to load the latest saved status line reading. While the page is open, the app also loads it at the interval under **Settings → AI Tool Limits → Refresh**. The capture time is when the command ran. Claude Code can reuse its last response’s data when it redraws the status line. The page hides percentages after the window resets or five minutes after capture. Claude Code provides subscription rate limits when the plan and CLI session support them.

If Claude Code sends a status line update without usable limits, the last reading for the same history profile stays with its original capture time. An update with only one window replaces the whole reading, because the missing window has no new value.

The command saves the two windows and the capture time in `token-monitor-rust-limits.json` in the active Claude Code config folder. Set `CLAUDE_CONFIG_DIR` to the same folder when starting both apps if you use a custom folder. Separate config folders have separate readings. Provider sign-in stays in Claude Code. [Optional profile history](WINDOWS_QUOTA_HISTORY.md) · [Parity checklist](PARITY_CHECKLIST.md#10-limits-and-subscriptions-for-the-first-two-tools)

## Windows replay

I sent the same generated percentages and reset times through the Rust status line command and the quota mapper from Javis v0.108.0. Both matched on the session and weekly readings. The replay calls the pinned reference mapper locally and uses its response fields for the comparison. [Reference source](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/providers/claude/limits.js)

| Window | Reference used | Windows remaining |
| --- | ---: | ---: |
| Five hours | 12% | 88% |
| Weekly | 34.5% | 65.5% |

I also checked the missing-file, weekly-only, passed-reset, stale, and empty states and read a separate profile’s output to verify isolation. The replay records the refresh-to-render times, window text, and executable checksum. It uses generated status line input. [Replay script](../benchmarks/windows_claude_limits.py) · [Raw results](../benchmarks/windows_claude_limits_results.json)
