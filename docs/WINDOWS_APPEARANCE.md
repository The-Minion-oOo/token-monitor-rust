# Windows appearance

Open **Settings → Appearance** to choose Follow system, Light, Dark, or Classic. Follow system is the default for a new profile and for an existing profile with no saved theme, as in Javis. A saved theme stays as it was. Text size can be Standard, Larger, or Largest. The larger sizes scale the interface text and usage details. The Dashboard follows them too, except for its large totals. Zoom is saved separately. **Ctrl +**, **Ctrl −** and **Ctrl 0** change it in the main window and in the Dashboard.

**Custom colors and theme code** changes the background, text, muted text, accent, and chart colors. Each swatch opens a picker with a HEX field. The arrow button beside a changed color restores the preset, and the one beside **Interface Theme** restores all five. Follow system keeps separate changes for Light and Dark. Copy a theme code to share the five colors, or paste a Javis code to apply it.

**Vendor Colors** changes the color used for each tool, model vendor, and quota provider. Charts use one color for each vendor, as in Javis, so two models from the same vendor share a color. Tools that Rust doesn't recognize use **Other tools**. On the Limits pages, the bars and the mark beside the selected provider use the same colors. Javis also lists Moonshot. I left it out because Rust has no Moonshot limits, and Moonshot models already use the Kimi color.

Changes save as soon as you make them. The window previews a slider or color while you drag and saves when you let go. Arrow keys work the same way. Zoom changes when you let go. A typed percentage applies when you press Enter or leave the field.

If Rust can't read the saved settings, it leaves the file in place. The next change tries the file again. A damaged file is kept beside the new one as `appearance.unreadable-1.json`.

On Windows 11, manual Light also sets a matching title bar. Earlier builds use the native window theme. [Windows title bar support](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute)

The order and visibility of tool rows are under **Settings → Collection**. A choice saved here in an earlier build is copied there once. The headline total still includes all tracked tools. Exports and Android Hub reports also keep complete usage.

Turn on **Compact detail tokens** to use shorter token counts in Tools, Models, Projects, and Sessions. Click any detail count or press Enter or Space to switch the detail counts back to exact numbers for the current run. [Comparison](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/docs/WINDOWS_MATCHED_PARITY.md#compact-detail-token-counts)

![Earlier Appearance section with Light and Largest saved.](assets/windows-settings-appearance.jpg)

[Original test capture](assets/windows-appearance.jpg)

## Compare with Javis

I tested Light, Largest text, and saved tool order and visibility in Javis v0.108.0 and Rust. Javis applies tool order and visibility to its Tools list. Rust applied the choices to the per-tool rows in its usage summaries, and the saved order now applies to **Tools**. [Javis appearance and tool settings](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/configuration.md#widget-gui)

Both apps kept 400 tokens in the full Today total when I hid Codex from the tool rows. The Rust replay checked both rows hidden and confirmed that the export and Hub still included 140 Codex tokens and 260 Claude Code tokens. I saved Light, Largest, and Claude Code first through Windows Settings in the original capture, then checked the order in Home and Dashboard. [Focused replay data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_appearance_results.json)

```powershell
foreach ($engine in 'electron', 'rust') {
    uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_appearance.py $engine `
        --output "$env:TEMP\windows-appearance-$engine.json"
    if ($LASTEXITCODE -ne 0) { throw "$engine appearance replay failed" }
}
```

## Code cleanup

I scanned the 27 Rust source files already in the build. Home layout and Appearance now share the controls for showing and moving rows. The window, charts, calendar, Floating Bubble, and Edge Dock use the same palette. Appearance uses the existing local settings writer and leaves collection on its existing path.

## Large Windows replay

I repeated the 3,160-session replay on Windows build 26300 with the same pinned Tokscale scanner. Each app ran eight fresh launches, eight launches with saved profiles, and two runs of eight live updates. Today totals matched at every live update. Rust also checked Yesterday, This Month, and Last 30 Days. The large replay used the default Rust appearance. Light, Largest, and tool-row changes were checked separately above.

| Median | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today | 4.57 s | 3.34 s |
| Existing profile to Today | 1.72 s | 0.23 s |
| New turn to Today | 2.63 s | 1.93 s |
| Private memory, open | 757 MiB | 124 MiB |
| Private memory, hidden | 599 MiB | 126 MiB |

Open memory covers the whole app process tree with the Javis dashboard or Rust Home visible. The two hidden samples used 1.035 and 1.221 CPU-seconds per minute on Javis and 5.929 and 4.708 on Rust. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_appearance_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_appearance_rust_results.json) · [Replay setup](../benchmarks/README.md#repeat-the-replay)
