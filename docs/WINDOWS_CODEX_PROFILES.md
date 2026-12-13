# Codex profiles in Windows Limits

Use **Home → Codex limits → Codex accounts** to select the profile that Token Monitor uses for Codex quota checks. Open **Add an existing Codex profile**, enter a label and its full local folder path, and save it.

Prepare a separate folder for each sign-in. In a separate PowerShell session, set `CODEX_HOME` to the new folder and sign in using Codex. The CLI handles the sign-in and credential storage for that folder. [Codex authentication](https://learn.chatgpt.com/docs/auth#credential-storage)

```powershell
$env:CODEX_HOME = Join-Path $env:USERPROFILE '.codex-work'
New-Item -ItemType Directory -Path $env:CODEX_HOME -Force
codex login
```

Select the saved profile and choose **Check profile**. Review the account and workspace that Codex reports, then choose **Confirm switch**. Token Monitor verifies the same identity again before saving the choice. Cancel closes the preview. A failed check or save keeps the previous selection. If the selected profile signs in to a different account later, reopen the picker and confirm the new account.

The selection applies to Codex quota checks and history in Token Monitor. Javis also offers a separate switch for the system-wide Codex sign-in. That workflow is tracked in final acceptance. [Javis account switching](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/providers/codex/accountService.js) · [Final acceptance](PARITY_CHECKLIST.md#18-migration-and-release-acceptance)

## Windows replay

I used generated Codex App Server replies in separately configured folders. The replay checks preview and cancellation, an identity change during confirmation, a signed-out profile, a rejected settings write, restart, and switching back to Default. It checks that a changed identity is rejected after either profile is confirmed and that the App Server does not inherit unrelated credential overrides. [Replay script](../benchmarks/windows_codex_switching.py) · [Raw results](../benchmarks/windows_codex_switching_results.json)
