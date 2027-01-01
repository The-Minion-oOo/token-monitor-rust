# Codex profiles in Windows Limits

Open **Settings → AI Tool Limits → Codex** to select the profile that Token Monitor uses for Codex quota checks.

## Add an account

**Add Codex account** runs `codex login` of the installed Codex, only after a click. It uses the saved proxy. Codex opens the browser, and the settings show its link and what it prints.

Each account gets a new folder in the profile of Token Monitor that only your Windows account can open. Codex writes the new sign-in there. The one in your own Codex folder stays as it is. Token Monitor doesn’t log or send what Codex writes, and it opens it only for a [switch](#switch-codex-to-another-account). After **Cancel**, a failure, ten minutes without an end or a closed app, the folder is deleted. If the app crashes during a sign-in, the next start deletes it.

Javis also lists the workspaces of the new sign-in, for which it reads and sends its token. Token Monitor doesn’t. The account keeps the workspace that Codex signed in to. [Codex authentication](https://learn.chatgpt.com/docs/auth)

## Switch Codex to another account

An account that was added here can become the one that Codex uses on this computer. On the Limits page or on the Codex card of the Edge Dock, point at its name and choose **Switch**. In the settings, choose **Use … in Codex** below it. The tray menu lists the accounts under **Codex** once there are two. Nothing is switched without a click.

![The Switch button on the Limits page and the accounts in the settings](assets/windows-matched/codex-switch.jpg)

![The Switch button on the Edge Dock card, before and after a switch](assets/windows-matched/codex-switch-dock.jpg)

On the card only the button itself switches. A click on the line around it opens Home, as before. The check mark shows the account in use.

- **The account Codex had stays.** Its sign-in is saved in the private folder of its own account first. If it wasn’t in the list yet, it is added under its email address.
- **Codex gets the sign-in as a whole file.** If saving or writing fails, Codex keeps the one it had.
- **Only the newest copy is used.** Codex renews its sign-in, and an older copy can stop working then. While Codex uses an account, Token Monitor reads that account through Codex’s own folder. No check runs during a switch.
- **Nothing is sent.** For a switch, Token Monitor reads the sign-in files on this computer to compare the account and workspace.

Restart Codex if it is open. A running Codex can keep the account it started with.

Token Monitor doesn’t switch when Codex keeps its sign-in in the password store of the computer, when Codex uses an API key, or when the sign-in file is a link. An account that Codex uses can’t be removed until you switch to another one.

I tested this with generated sign-ins and a stand-in for Codex, and not with real accounts. [Replay script](../benchmarks/windows_codex_switching.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_codex_switching_results.json)

## Remove an added account

**Remove** under an account that was added here asks first. Then Token Monitor stops reading it, runs `codex logout` for its folder and deletes the folder. If Codex can’t sign out, the folder is deleted all the same, and the settings say that OpenAI may keep the session until it expires. To remove the selected profile, select another one first.

Only a folder that this app made for an account is deleted. Your own Codex folder, a folder you prepared yourself and a link in place of the folder stay, and Codex isn’t started for them.

I tested adding and removing with a stand-in program, and not with a real sign-in.

## Add a folder of your own

Open **Add an existing Codex profile**, enter a label and its full local folder path, and save it. Prepare a separate folder for each sign-in. In a separate PowerShell session, set `CODEX_HOME` to the new folder and sign in using Codex. The CLI handles the sign-in and credential storage for that folder. [Codex authentication](https://learn.chatgpt.com/docs/auth#credential-storage)

```powershell
$env:CODEX_HOME = Join-Path $env:USERPROFILE '.codex-work'
New-Item -ItemType Directory -Path $env:CODEX_HOME -Force
codex login
```

Select the saved profile and choose **Check profile**. Review the account and workspace that Codex reports, then choose **Confirm switch**. Token Monitor verifies the same identity again before saving the choice. Cancel closes the preview. A failed check or save keeps the previous selection. If the selected profile signs in to a different account later, reopen the picker and confirm the new account.

The selection applies to Codex quota checks and history in Token Monitor. The account that Codex itself uses has [its own switch](#switch-codex-to-another-account).

## Several profiles at once

Each other profile has an **Also show** switch under the selected one. While it is on, Token Monitor asks Codex about that folder too, at the refresh interval of the limits, and shows the account with its label on Home, the Dashboard and the Limits page. It also goes to the other computers when limits are shared. A profile you add starts switched on. One saved by an earlier version, and Default while another profile is selected, wait for their switch.

For several workspaces, prepare one folder for each and choose the workspace while signing in. When two folders are signed in to the same account and workspace, it is shown once. Each check runs the app server of Codex with that folder, like the check of the selected profile. A check never writes `auth.json`, and a folder that is switched off is not opened.

Once several accounts are shown, drag one by its grip in the Codex settings to change their order, or focus the grip and use the arrow keys.

Alerts and the switch confirmation still follow the selected profile.

## Windows replay

I used generated Codex App Server replies in separately configured folders. The replay checks preview and cancellation, an identity change during confirmation, a signed-out profile, a rejected settings write, restart, and switching back to Default. It checks that a changed identity is rejected after either profile is confirmed and that the App Server does not inherit unrelated credential overrides. [Replay script](../benchmarks/windows_codex_switching.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_codex_switching_results.json)
