# Windows preview 2 upgrade check

I extracted the published preview 1 ZIP and the preview 2 ZIP into separate folders. Both builds used the bundled Tokscale scanner and the same isolated Windows profile.

![Upgrade test showing 210 tokens retained for Yesterday after switching to preview 2. The clean control shows zero yesterday.](assets/windows-preview-2.png)

Preview 1 recorded 350 tokens today and 210 yesterday. I quit preview 1, moved the old synthetic log and scanner cache out of the scan, and added a new turn. Preview 2 showed 560 today, retained 210 yesterday, and showed 770 in Last 30 Days. The same preview 2 build showed zero yesterday and 560 in Last 30 Days after I moved the saved archive out of the test profile.

## Separate Android pairing

I paired the released Android v0.108.0 r1 app in an emulator with the Hub from the extracted preview 2 ZIP. With a separate synthetic fixture, the **TOTAL** view showed 560,000 tokens, $2.20 in estimated cost, and 210,000 unpriced tokens. After a new priced turn, it updated to 770,000 tokens and $3.55 while the unpriced count stayed at 210,000. The 401-day-old turn counted toward **TOTAL** and fell outside the daily chart’s displayed range.

## Repeat the check

Download both release ZIPs and verify them against their checksum files. Run the replay from the repository root. It uses a temporary Windows profile and generated logs.

```powershell
uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python benchmarks/windows_preview_upgrade.py `
  'C:\path\to\token-monitor-rust-v0.1.0-preview.1-windows-x64.zip' `
  'C:\path\to\token-monitor-rust-v0.1.0-preview.2-windows-x64.zip'
```

[Preview 1 ZIP](https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag/v0.1.0-preview.1) · [Preview 2 ZIP](https://github.com/The-Minion-oOo/token-monitor-rust/releases/tag/v0.1.0-preview.2) · [Measured totals and checksums](../benchmarks/windows_preview_upgrade_results.json)
