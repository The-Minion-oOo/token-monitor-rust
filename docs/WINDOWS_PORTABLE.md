# Portable Windows preview

Download the Windows x64 ZIP from GitHub and extract the whole folder. Open `token-monitor-rust.exe`, then use the **Token Monitor Rust** tray icon to show usage. Keep `tokscale.exe` beside the app. [Preview 2 download](https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag/v0.1.0-preview.2)

The preview reads Codex and Claude Code logs and stores its cache and usage history under `%LOCALAPPDATA%\TokenMonitorRust`. It can run alongside Javis’s Token Monitor with its own app data. The build is unsigned.

Preview 2 adds All Time usage and estimated cost. Use **Refresh prices** in the Windows **All Time** view to update the pricing catalogs. The optional Hub serves the new range to the Android companion’s **TOTAL** view. [Usage and pricing](https://github.com/The-Minion-oOo/token-monitor-rust/blob/main/docs/WINDOWS_HISTORY.md#all-time-and-estimated-cost) · [Android Hub setup](https://github.com/The-Minion-oOo/token-monitor-rust/blob/main/docs/ANDROID_HUB.md)

## Upgrade from preview 1

Choose **Quit** in the preview 1 tray menu. Extract preview 2 into a new folder and launch it from the same Windows account. The new copy opens the usage history in the existing Rust profile.

## Verify the ZIP

Compare the SHA-256 printed by PowerShell with the checksum supplied on the release page.

```powershell
Get-FileHash .\token-monitor-rust-v0.1.0-preview.2-windows-x64.zip -Algorithm SHA256
```
