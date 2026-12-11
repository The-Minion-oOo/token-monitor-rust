# Portable Windows preview

Download the Windows x64 ZIP from GitHub and extract the whole folder. Open `token-monitor-rust.exe`, then use the **Token Monitor Rust** tray icon to show usage. Keep `tokscale.exe` beside the app. [Preview download](https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag/v0.1.0-preview.1)

The preview reads Codex and Claude Code logs and stores its cache and usage history under `%LOCALAPPDATA%\TokenMonitorRust`. It can run alongside Javis’s Token Monitor with its own app data. The build is unsigned.

The optional Hub sends aggregate usage and live updates to the Android companion. [Android Hub setup](https://github.com/The-Minion-oOo/token-monitor-rust/blob/main/docs/ANDROID_HUB.md)

## Verify the ZIP

Compare the SHA-256 printed by PowerShell with the checksum supplied on the release page.

```powershell
Get-FileHash .\token-monitor-rust-v0.1.0-preview.1-windows-x64.zip -Algorithm SHA256
```
