# Codex profiles in Windows Limits

Open **Settings → AI Tool Limits → Codex** to select the profile that Token Monitor uses for Codex quota checks. Open **Add an existing Codex profile**, enter a label and its full local folder path, and save it.

Prepare a separate folder for each sign-in. In a separate PowerShell session, set `CODEX_HOME` to the new folder and sign in using Codex. The CLI handles the sign-in and credential storage for that folder. [Codex authentication](https://learn.chatgpt.com/docs/auth#credential-storage)

```powershell
$env:CODEX_HOME = Join-Path $env:USERPROFILE '.codex-work'
New-Item -ItemType Directory -Path $env:CODEX_HOME -Force
codex login
```

Select the saved profile and choose **Check profile**. Review the account and workspace that Codex reports, then choose **Confirm switch**. Token Monitor verifies the same identity again before saving the choice. Cancel closes the preview. A failed check or save keeps the previous selection. If the selected profile signs in to a different account later, reopen the picker and confirm the new account.

The selection applies to Codex quota checks and history in Token Monitor. Javis also offers a separate switch for the system-wide Codex sign-in. That workflow is tracked in final acceptance. [Javis account switching](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/providers/codex/accountService.js) · [Final acceptance](PARITY_CHECKLIST.md#18-migration-and-release-acceptance)

## Several profiles at once

Each other profile has an **Also show** switch under the selected one. While it is on, Token Monitor asks Codex about that folder too, at the refresh interval of the limits, and shows the account with its label on Home, the Dashboard and the Limits page. It also goes to the other computers when limits are shared. A profile you add starts switched on. One saved by an earlier version, and Default while another profile is selected, wait for their switch.

For several workspaces, prepare one folder for each and choose the workspace while signing in. When two folders are signed in to the same account and workspace, it is shown once. Each check runs the app server of Codex with that folder, like the check of the selected profile. Token Monitor never writes `auth.json`, and a folder that is switched off is not opened.

Once several accounts are shown, drag one by its grip in the Codex settings to change their order, or focus the grip and use the arrow keys.

Alerts and the switch confirmation still follow the selected profile.

## Windows replay

I used generated Codex App Server replies in separately configured folders. The replay checks preview and cancellation, an identity change during confirmation, a signed-out profile, a rejected settings write, restart, and switching back to Default. It checks that a changed identity is rejected after either profile is confirmed and that the App Server does not inherit unrelated credential overrides. [Replay script](../benchmarks/windows_codex_switching.py) · [Raw results](../benchmarks/windows_codex_switching_results.json)
