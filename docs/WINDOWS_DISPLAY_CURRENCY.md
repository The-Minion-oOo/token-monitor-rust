# Display currency on Windows

Open **Settings → Main → Stats & currency** and choose a currency. It’s saved right away. **Auto** uses the downloaded rate. **Manual** starts with the rate in use and takes one of my own, in units of that currency per US dollar. Home uses that currency for estimated costs and model costs wherever estimates are available. Saved usage and the Android Hub still use USD.

![Display currency in Main with a manual EUR rate.](assets/windows-matched/main-currency-rust.jpg)

[Earlier Appearance capture](assets/windows-settings-currency.jpg)

[Original test capture](assets/windows-display-currency.jpg)

Automatic rates refresh when the app starts and every six hours, and can also be refreshed from Settings. While everything is in US dollars, the app downloads no rates, unless I turn on **Refresh exchange rates while showing USD**. Windows keeps the last downloaded rate for offline use. If the first download fails, Settings labels the built-in rate so it’s clear where the estimate came from. [Exchange rate feed](https://github.com/fawazahmed0/exchange-api)

Every amount has the decimals of its currency, two or none for yen and won, with grouped thousands as in Javis v0.113.0. A very small estimate rounds to `$0.00` or `JP¥0`, the same as no cost. Under the totals, and on Models and Tools, hover over it to see the amount. Screen readers get it too.

If the saved currency file can’t be read, rate refreshes leave it alone. The next change tries the file again first. If it opens, Settings loads your saved rates to check before you save. If its contents are damaged, the app keeps it beside the new file as `display-currency.unreadable-1.json`.

## Compare with Javis

I ran Javis v0.108.0 and the Rust build with the same generated Codex and Claude Code logs. Each app counted 400 tokens and reported $3.00 through the Hub. The Windows estimates matched before and after restart. At the time, Rust also added the currency code. Estimates now show only the symbol, as in Javis.

| Rate | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Manual 0.90 EUR per USD, with 0.75 cached | €2.70 | €2.70 EUR |
| Cached 155.50 JPY per USD | JP¥467 | JP¥467 JPY |

I also opened Rust with no cached rates and watched Windows download all 14 supported rates. I saved the manual EUR rate from Settings and checked Home and the authenticated Hub again. The refresh tests cover a failed download and an older response to verify that the last good rate survives restart. [Javis currency formatting](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/currency.js) · [Currency replay output](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_currency_results.json)

```powershell
foreach ($engine in 'electron', 'rust') {
    uv run --with psutil==7.2.2 --with websocket-client==1.9.2 python -B benchmarks/windows_currency.py $engine `
        --output "$env:TEMP\windows-currency-$engine.json"
    if ($LASTEXITCODE -ne 0) { throw "$engine currency replay failed" }
}
```

## Large Windows replay

I repeated the 3,160-session benchmark on Windows 11 build 26300 using the pinned Tokscale scanner. Both apps were set to USD for this run. Each completed eight fresh launches, eight launches with saved profiles, and sixteen live updates. The Today totals matched at every update. Rust also checked Yesterday, This Month, and Last 30 Days.

| Median | Javis v0.108.0 | Rust |
| --- | ---: | ---: |
| Fresh profile to Today | 4.75 s | 3.51 s |
| Existing profile to Today | 1.99 s | 0.24 s |
| New turn to Today | 2.68 s | 1.93 s |
| Private memory, open | 755 MiB | 124 MiB |
| Private memory, hidden | 590 MiB | 125 MiB |

Open memory includes the whole app process tree with the Javis dashboard or Rust Home visible. The slowest live update took 2.815 s on Javis and 1.960 s on Rust. In the two 20-second hidden samples, Javis used 1.27 and 1.36 CPU-seconds per minute and Rust used 6.35 and 10.42. [Javis run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_currency_electron_results.json) · [Rust run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_currency_rust_results.json) · [Replay setup](../benchmarks/README.md#repeat-the-replay)
