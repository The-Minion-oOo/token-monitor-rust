# Display currency

[All features](../README.md#settings) · **Where:** Settings → Main → Stats & currency · **Systems:** Windows, macOS, Linux

## Summary

Costs are calculated in US dollars and can be shown in one of 15 currencies. The default is USD. Exchange rates are downloaded only when a conversion needs them, or you can type your own.

## Details

### Choosing a currency

**Currency** offers USD, AUD, BRL, CAD, CHF, CNY, EUR, GBP, HKD, INR, JPY, KRW, SGD, TRY and TWD. JPY and KRW show no decimals; the others show two. A very small cost can round to zero. Hovering over it shows the amount.

| Setting | Choices | Default |
| --- | --- | --- |
| Currency | The 15 above | USD |
| Exchange rate | Auto, Manual | Auto |
| Refresh exchange rates while showing USD | On, Off | Off until rates have been downloaded once |

**Manual** starts from the rate in use and is entered as **1 USD =** that many units. With **Auto**, the line under it names the source, and **Refresh rates** fetches again:

| Shown | Meaning |
| --- | --- |
| Downloaded rate with a day | The last downloaded rate |
| Manual rate | Your own value |
| Built-in estimate | Nothing downloaded yet |

### When rates are downloaded

Rates are refreshed every six hours, and after a failure every 15 minutes. This happens while a non-USD currency is set to Auto, while a subscription or top-up is recorded in another currency, or while the USD switch is on. Otherwise nothing is downloaded.

The rates come from a public exchange rate feed on cdn.jsdelivr.net, with currency-api.pages.dev as a second address. The request carries no usage or account data. An answer older than the saved rates is ignored.

Settings and the last rates are saved in `display-currency.json`, so they work offline.

## How it works

```mermaid
flowchart LR
  A["Chosen currency"] --> B["display_for"]
  C["Manual rate"] --> B
  D["Saved rates"] --> B
  E["Rate feed"] --> D
  B --> F["Rate and source"]
  F --> G["Costs on screen"]
```

1. `currency.rs` holds the list of currencies and your choices.
2. `feed.rs` parses the downloaded answer and rejects a partial one.
3. `display_for` picks the rate: USD, then your own, then the saved download, then the built-in estimate.
4. Every cost on screen is multiplied by that rate. Stored costs stay in US dollars.

### Code preview

From [`src/windows/currency.rs`](../../src/windows/currency.rs):

```rust
let currency = Currency::find(code);
let (rate, source) = if currency.code == "USD" {
    (1.0, Source::Usd)
} else if let Some(&rate) = self.saved.overrides.get(currency.code) {
    (rate, Source::Manual)
} else if let Some(cache) = &self.saved.cache
    && let Some(&rate) = cache.rates.get(currency.code)
{
    (rate, Source::Saved(cache.date))
} else {
    (currency.initial_rate, Source::Initial)
```

A manual rate always wins over a downloaded one.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/currency.rs`](../../src/windows/currency.rs) | Settings, refresh and formatting | `RateCache` |
| [`src/windows/currency/feed.rs`](../../src/windows/currency/feed.rs) | Reads the rate feed | `Rates` |

## Limits

- Only the 15 listed currencies are offered.
- Conversion uses today's rate for past days as well.
- The built-in estimate can be far from the real rate.

## More

- [Subscriptions](subscriptions.md)
- [Model pricing](model-pricing.md)
- [Display currency on Windows](../WINDOWS_DISPLAY_CURRENCY.md)
