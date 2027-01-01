# Windows shortcuts and launch at sign-in

Open **Settings → Window → Main Window**. Click **Record** and press a combination to save it and make it active. Esc cancels. The button then shows the shortcut, and clicking it records another. The shortcut opens a hidden or unfocused window and hides it when it has focus. **Clear** turns it off and is only available when there is a shortcut to clear. A replacement that Windows cannot register leaves the previous shortcut active.

Use Ctrl or Alt, with optional Shift, and a letter, number, Space, Tab, Enter, or F1–F24 except F12. Windows reserves Windows-key shortcuts and F12. [Windows hotkey rules](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-registerhotkey)

Opening the app again shows the window that is already running for that profile.

In **Settings → General**, **Start at login** adds the current copy to the Run entries for your Windows account. Windows **Settings → Apps → Startup** controls whether the entry is allowed to run. The window opens at sign-in, as in Javis’s app. With **Hide taskbar icon** on, the app stays in the tray. An entry from a version that always started in the tray is changed once this version runs. If you move the portable folder, open the new copy and register it there. [Windows sign-in entries](https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys)

![Current Main Window tab showing the shortcut recorder.](assets/windows-matched/window-main-tab-rust.jpg)

[Earlier Window shortcut layout](assets/windows-matched/window-shortcut-rust.jpg)

[Earlier General layout](assets/windows-settings-general.jpg)

[Original test capture](assets/windows-shortcuts.jpg)

## Compare with Javis

In Javis v0.108.0 tray mode, I pressed Ctrl+Alt+F10 from the second display. It opened the tray window focused with 400 tokens. Pressing it again while focused hid the window. Rust uses the same two actions in its main window and showed 400 tokens from the same generated logs. Javis offers a login item through Electron. Rust writes a per-user Windows Run entry for the portable executable. [Javis shortcut handling](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/main.js#L6572-L6600) · [Javis sign-in handling](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/electron/main.js#L2460-L2488)

## Windows checks

| Check | One active display | Two extended displays |
| --- | ---: | ---: |
| Shortcut opened the hidden window | 1/1 | 2/2 |
| Shortcut hid the focused window | 1/1 | 2/2 |

On two extended displays I opened the app from a foreground window on each screen. I also tested a visible but unfocused window and a conflict with a combination held by a separate test app. The old shortcut continued to work after the failed edit. The focus and conflict checks are in the earlier replay recorded separately in the results. I confirmed the final build’s show and hide paths, then restored the original display arrangement. [Focused Windows results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_shortcuts_results.json)

I launched the final portable copy from a folder with spaces using the same arguments as its sign-in entry. That version still started in the tray, so Home stayed hidden until I used the shortcut. I recorded and saved a new combination, hid the window, restarted the app, and used the saved combination to open it again.

The native registry test used an isolated key to register, update, and remove the command. It also checked that a stale Settings view could not remove a replacement command. I tested the launch command inside the existing Windows session. A full Windows sign-out and sign-in was outside this run.

To repeat the Rust shortcut check, launch this from the repository root. Use another window on each active display to press Ctrl+Alt+F10, then press it again while Rust has focus. The replay writes events to the chosen profile folder and closes after six minutes. Write `quit` to `commands.txt` in that folder to stop the replay sooner.

```powershell
$shortcutReplay = Join-Path $env:TEMP ('token-monitor-shortcuts-' + [Guid]::NewGuid())
uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_shortcuts.py rust `
    --start-in-tray --display-count 2 --profile $shortcutReplay
```

## Code cleanup

I scanned the 36 Rust files already in the build. The shortcut uses the existing native window and action queue, and the sign-in command uses the same tray startup flow. An empty shortcut has no listener or Windows hotkey registration.

## Large Windows replay

I repeated the 3,160-session replay on Windows build 26300 using the same pinned Tokscale scanner. Each app kept its default shortcut off. Today totals matched at all 16 live updates. Rust also checked Yesterday, This Month, and Last 30 Days.

| Measure per app | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today, median of 8 | 4.53 s | 3.35 s |
| Existing profile to Today, median of 8 | 1.72 s | 0.23 s |
| New turn to Today, median of 16 | 2.66 s | 1.93 s |
| Fresh profile to history, median of 8 | — | 10.01 s |
| Existing profile to history, median of 8 | — | 0.23 s |
| Private memory, open, median of 2 runs | 806 MiB | 124 MiB |
| Private memory, hidden, median of 2 runs | 644 MiB | 126 MiB |
| Open CPU, both 20-second samples | 0.377 / 0.705 CPU-s/min | 0.235 / 0.047 CPU-s/min |
| Hidden CPU, both 20-second samples | 0.939 / 1.502 CPU-s/min | 5.786 / 7.148 CPU-s/min |

Open memory includes the app and child processes while the Javis dashboard or Rust Home is visible. Timing uses visible Today text in Javis and a render event in Rust. Rust used more CPU in both hidden-window samples. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_shortcuts_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_shortcuts_rust_results.json) · [Replay setup](../benchmarks/README.md#repeat-the-replay)
