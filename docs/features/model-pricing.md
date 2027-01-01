# Model pricing and names

[All features](../README.md#settings) · **Where:** Settings → Collection → Models and pricing · **Systems:** Windows, macOS, Linux

## Summary

Costs come from public model price catalogs. You can set your own rates for a model, give it a display name, and group models that are the same. Automatic price refresh is off by default.

## Details

### Catalog prices

**Refresh prices** downloads the pricing catalogs (LiteLLM, OpenRouter and models.dev) through the bundled scanner. With **Refresh prices automatically** on, this happens every hour, and a failed attempt is retried after five minutes.

### Your own rates

Choose a model, or type its **Model ID** and select **Load model**. Rates are in USD per million tokens.

| Field | Notes |
| --- | --- |
| Input, Output | At least one of them is required |
| Cache read | Optional |
| Cache write, 1-hour cache write | Optional |

A blank field uses the scanner's default. Zero means free. When a current price is found, the fields are filled in for you to check before **Save rates**. **Remove custom rates** goes back to the catalog price. **Custom model pricing** lists your overrides with Edit and Remove.

### Names and grouping

**Model display name** with **Save name** renames a model in usage, trends, projects and sessions. **Other model IDs** takes comma-separated IDs that should share that name. Names are up to 64 characters.

| Setting | Choices | Default |
| --- | --- | --- |
| Refresh prices automatically | On, Off | Off |
| Model alias grouping | Off, Group duplicates, Hide provider prefixes | Off |

### What is saved and shared

Names are stored in `model-aliases.json`, your rates in a custom pricing file in the app's scanner cache. Names and rates are also among the settings that can be shared through a Hub, see [Shared data](shared-data.md). If the saved rates changed while you were editing, you are asked to load the model again.

## How it works

```mermaid
flowchart LR
  A["Price catalogs"] --> B["Scanner"]
  C["Your rates"] --> B
  B --> D["Cost per model"]
  E["Display names and grouping"] --> F["Labels on pages"]
  D --> F
  C --> G["Shared settings on a Hub"]
  E --> G
```

1. The settings card is drawn by `model_settings.rs`.
2. Saved rates are written in the scanner's own override format, so costs are recalculated by the scanner.
3. `managed_prices` in `tokscale_inputs.rs` keeps the app's copy of that file.
4. `aliases.rs` resolves a model ID to its name or group.
5. `shared_draft` and `apply_shared_changes` move names and rates to and from a Hub.

### Code preview

From [`src/usage/tokscale_inputs.rs`](../../src/usage/tokscale_inputs.rs):

```rust
/// Move no data. The original app cache is a compatibility input on first use.
pub(crate) fn managed_prices(cache: &Path) -> io::Result<PathBuf> {
    let local = cache.join(LOCAL_PRICES);
    if !local.try_exists()?
        && let Some(bytes) = read_bytes(&cache.join(PRICES), PRICE_BYTES)?
    {
        serde_json::from_slice::<Map<String, Value>>(&bytes)?;
        write_changed(&local, bytes, PRICE_BYTES)?;
    }
    Ok(local)
}
```

The first run copies an existing override file, and later changes go to the app's local copy.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/model_settings.rs`](../../src/windows/model_settings.rs) | Rates and names in Settings | `Pricing` |
| [`src/windows/model_settings/aliases.rs`](../../src/windows/model_settings/aliases.rs) | Name resolution and grouping | `Grouping` |
| [`src/usage/tokscale_inputs.rs`](../../src/usage/tokscale_inputs.rs) | Custom pricing file for the scanner | `managed_prices` |
| [`src/usage/prices.rs`](../../src/usage/prices.rs) | Automatic catalog refresh | `RETRY` |

## Limits

- Rates are per model. The app has no separate fields for tiered pricing.
- Costs are estimates from token counts, not a provider's bill.
- Days that are kept only as token totals cannot be priced again.

## More

- [Tools and models](tools-and-models.md)
- [Display currency](display-currency.md)
- [Collection](collection.md)
- [Model pricing on Windows](../WINDOWS_MODEL_PRICING.md)
