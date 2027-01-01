# Custom model pricing on Windows

Open **Settings → Collection → Models and pricing** and choose a model or enter its exact ID and click **Load model**. Enter a display name and click **Save name** to recognize it in Windows usage, trends, project and session views. Session search accepts the display name and the original ID.

![Current Models settings showing the saved synthetic alias and rates.](assets/windows-settings-models.jpg)

[Original test capture](assets/windows-model-pricing.jpg)

Enter rates in USD per million tokens and click **Save rates**. Input, output, cache reads, and both cache-write durations use the same override format as Tokscale. At least one input or output rate is required. Zero is an explicit free rate. **Remove custom rates** returns that model to Tokscale's usual pricing lookup.

Windows and the Android Hub use the same recalculated costs for Today, This Month, and All Time when those estimates are available. Windows display names stay on the desktop, and the Hub sends the original model IDs.

## Compare with Javis

I ran the packaged Javis v0.108.0 build and the Rust build against the same generated Codex and Claude Code logs. The fixture covers cached input, Codex reasoning, and both Claude Code cache-write durations. The token counts and custom costs matched, including after restart.

| Period | Tokens in both apps | Javis v0.108.0 | Rust |
| --- | ---: | ---: | ---: |
| Today | 400 | $0.00300 | $0.00300 |
| This Month | 660 | $0.00476 | $0.00476 |
| All Time | 660 | $0.00476 | $0.00476 |

I changed the Codex input rate from $6 to $8 in Windows Settings with the app running. Today moved from $0.00300 to $0.00316 in Home and the Android Hub while the 400 tokens stayed the same. The Android stream's initial cost snapshot also matched the authenticated Hub response.

After deleting yesterday's fixture log, the daily archive retained 260 tokens. This Month still showed 660 tokens with cost unavailable. All Time reflected the remaining logs with 400 tokens and $0.00300. The daily archive stores token totals, so it cannot reprice a session whose log is gone.

[Javis pricing configuration](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/tokscaleCustomPricing.js) · [Pricing replay output](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_model_pricing_results.json)

```powershell
foreach ($engine in 'electron', 'rust') {
    uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_model_pricing.py $engine `
        --output "$env:TEMP\model-pricing-$engine.json"
    if ($LASTEXITCODE -ne 0) { throw "$engine model pricing replay failed" }
}
```

## Large Windows replay

I repeated the 3,160-session benchmark on Windows 11 build 26300 with the pinned scanner and default pricing settings. Both apps completed eight fresh launches, eight launches with saved profiles, and sixteen live updates. Every Today total matched. Rust also checked Yesterday, This Month, and Last 30 Days.

| Median | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today | 4.78 s | 3.38 s |
| Existing profile to Today | 1.94 s | 0.23 s |
| New turn to Today | 2.69 s | 1.97 s |
| Private memory, open | 763 MiB | 123 MiB |
| Private memory, hidden | 654 MiB | 125 MiB |

Open memory includes the whole app process tree with the Javis dashboard or Rust Home visible. The slowest live update took 3.06 s on Javis and 2.06 s on Rust. In the two 20-second hidden samples, Javis used 0.61 and 0.99 CPU-seconds per minute, and Rust used 5.55 and 6.30. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_model_pricing_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_model_pricing_rust_results.json) · [Replay setup](../benchmarks/README.md#repeat-the-replay)
