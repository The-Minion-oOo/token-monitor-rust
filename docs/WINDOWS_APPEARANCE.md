# Windows appearance and tool rows

Open **Settings → Appearance** to choose Dark, Light, or Follow Windows. Dark keeps the original Rust look and is the default. Text size can be Standard, Larger, or Largest. The larger sizes scale labels and usage details while keeping the headline total and app icon at their original size.

On Windows 11, manual Light also sets a matching title bar. Earlier builds use the native window theme. [Windows title bar support](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute)

Under **Tool rows**, use the checkboxes and Up or Down buttons to choose the order and visibility in Home and Dashboard usage summaries. Click **Save appearance** to apply and retain the choices. The headline total still includes all tracked tools. Exports and Android Hub reports also keep complete usage.

![Windows Appearance settings in Light with Largest text and Claude Code above Codex.](assets/windows-appearance.jpg)

## Compare with Javis

I tested Light, Largest text, and saved tool order and visibility in Javis v0.108.0 and Rust. Javis also has custom theme and vendor colors. Rust uses its existing palette for Dark and an equivalent light palette with the same layout. Javis applies tool order and visibility to its Tools list. Rust applies the choices to the per-tool rows in its usage summaries. [Javis appearance and tool settings](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/configuration.md#widget-gui)

Both apps kept 400 tokens in the full Today total when I hid Codex from the tool rows. The Rust replay checked both rows hidden and confirmed that the export and Hub still included 140 Codex tokens and 260 Claude Code tokens. I saved Light, Largest, and Claude Code first through the Windows Settings shown above, then checked the order in Home and Dashboard. [Focused replay data](../benchmarks/windows_appearance_results.json)

```powershell
foreach ($engine in 'electron', 'rust') {
    uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_appearance.py $engine `
        --output "$env:TEMP\windows-appearance-$engine.json"
    if ($LASTEXITCODE -ne 0) { throw "$engine appearance replay failed" }
}
```

## Code cleanup

I scanned the 27 Rust source files already in the build. Home layout and Appearance now share the controls for showing and moving rows. The window, charts, and calendar use the same two palettes. Appearance uses the existing local settings writer and leaves collection on its existing path.

## Large Windows replay

I repeated the 3,160-session replay on Windows build 26300 with the same pinned Tokscale scanner. Each app ran eight fresh launches, eight launches with saved profiles, and two runs of eight live updates. Today totals matched at every live update. Rust also checked Yesterday, This Month, and Last 30 Days. The large replay used the default Rust appearance. Light, Largest, and tool-row changes were checked separately above.

| Median | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today | 4.57 s | 3.34 s |
| Existing profile to Today | 1.72 s | 0.23 s |
| New turn to Today | 2.63 s | 1.93 s |
| Private memory, open | 757 MiB | 124 MiB |
| Private memory, hidden | 599 MiB | 126 MiB |

Open memory covers the whole app process tree with the Javis dashboard or Rust Home visible. The two hidden samples used 1.035 and 1.221 CPU-seconds per minute on Javis and 5.929 and 4.708 on Rust. [Javis run data](../benchmarks/windows_appearance_electron_results.json) · [Rust run data](../benchmarks/windows_appearance_rust_results.json) · [Replay setup](WINDOWS_PORTABLE_BENCHMARK.md#repeat-the-replay)
