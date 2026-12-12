# Portable Windows preview

Download the Windows x64 ZIP from GitHub and extract the whole folder. Open `token-monitor-rust.exe`, then use the **Token Monitor Rust** tray icon to show usage. Keep `tokscale.exe` beside the app. [Preview 4 download](https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag/v0.1.0-preview.4)

The preview reads Codex and Claude Code logs and stores its cache and usage history under `%LOCALAPPDATA%\TokenMonitorRust`. It can run alongside Javis’s Token Monitor with its own app data. The build is unsigned.

Open **Settings → Android Sync** to pair with the Android companion. The app remembers the chosen address and protects the pairing secret in your Windows profile. **Today**, **This Month**, and **All Time** show usage and estimated cost by model. [Android Hub setup](https://github.com/The-Minion-oOo/token-monitor-rust/blob/main/docs/ANDROID_HUB.md) · [Usage and pricing](https://github.com/The-Minion-oOo/token-monitor-rust/blob/main/docs/WINDOWS_HISTORY.md)

## Upgrade from an earlier preview

Choose **Quit** in the earlier preview’s tray menu. Extract preview 4 into a new folder and launch it from the same Windows account. The new copy opens the usage history in the existing Rust profile.

## Verify the ZIP

Compare the SHA-256 printed by PowerShell with the checksum supplied on the release page.

```powershell
Get-FileHash .\token-monitor-rust-v0.1.0-preview.4-windows-x64.zip -Algorithm SHA256
```
