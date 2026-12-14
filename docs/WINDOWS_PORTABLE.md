# Portable Windows preview

Sign in to GitHub and open a successful **Windows portable preview** run on `main`. Download the **windows-x64-portable-preview** artifact and extract the ZIP inside it. Open `token-monitor-rust.exe` from the extracted folder. Use the **Token Monitor Rust** tray icon to show usage. Keep `tokscale.exe` beside the app. [Windows builds](https://github.com/The-Minion-oOo/token-monitor-rust/actions/workflows/windows-portable.yml?query=branch%3Amain) · [GitHub artifact downloads](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/download-workflow-artifacts)

The preview reads Codex and Claude Code logs and stores its cache and usage history under `%LOCALAPPDATA%\TokenMonitorRust`. It can run alongside Javis’s Token Monitor with its own app data. The routine Windows workflow produces an unsigned build.

Open **Settings → Multi-device Sync** to pair with the Android companion. The app remembers the chosen address and protects the pairing secret in your Windows profile. **Today**, **This Month**, and **All Time** show usage and estimated cost by model. [Android Hub setup](https://github.com/The-Minion-oOo/token-monitor-rust/blob/main/docs/ANDROID_HUB.md) · [Usage and pricing](https://github.com/The-Minion-oOo/token-monitor-rust/blob/main/docs/WINDOWS_HISTORY.md)

## Upgrade from an earlier preview

Choose **Quit** in the earlier preview’s tray menu. Extract the new build into its own folder and open it from the same Windows account. The new copy opens the usage history in the existing Rust profile. Keep the earlier program folder until you have verified the new build.

## Verify the ZIP

Compare the SHA-256 printed by PowerShell with the value in the `.zip.sha256` file from the same build.

```powershell
Get-FileHash .\token-monitor-rust-*-windows-x64.zip -Algorithm SHA256
```
