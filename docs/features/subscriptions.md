# Subscriptions and top-ups

[All features](../README.md#dashboard) · **Where:** Dashboard window → Subscriptions; main window → Home, Subscriptions and Top-ups; Settings → Subscriptions · **Systems:** Windows, macOS, Linux

## Summary

Record what your AI services cost, and the app compares that with what their usage would have cost at API prices. You type the records yourself; the app never pays or bills anything. The list stays on this computer unless you agree to share it with a Hub.

## Details

### Records

| Kind | What you enter |
| --- | --- |
| Subscription | Service, price and currency, a cycle of 1 to 24 months or years, date of the first charge |
| Top-up ledger | Dated payments, with optional credited amount and balance left |

A record can be bound to an account or carry a name and note of its own. **Custom** covers a service that isn't in the list. A plan can be switched, stopped from renewing and resumed. A plan with an end date ends that day even if it was set to renew. Deleting asks for a second click.

Accounts come from the ones you have under [tool limits](limits.md). A record keeps a key for the account, never the email address shown beside it.

### What you see

Each service gets a card with its accounts, total paid and monthly cost, against this month's usage value. Filters are **All**, **Active**, **Top-ups**, **Unbound** and **Ended**, and the sort is by cost, next charge or name. A chart shows monthly spend as **Monthly avg** or **Billed**, and a calendar marks charges, top-ups and end dates.

Home shows the same records in a narrow page with month, year and total figures, the next three payments and twelve months of spend. It appears once you have a record. Pointing at an account name under **Limits** shows its plan or ledger.

### Usage value

The multiple is this calendar month's estimated API cost for the service, divided by the monthly share of its active plans plus this month's top-ups. Accounts of one service share it. If some models have no price, the amount is marked partial and the multiple is a minimum.

### Top-up balances

A ledger bound to an account takes the balance the provider reports, when it is money in a currency. Otherwise the last balance you typed counts. From the spending pace the app estimates the day the balance runs out. A later top-up hides a typed balance until you record a new one.

### Currencies

Amounts are kept in their own currency and converted with the [display rates](display-currency.md). A currency with no rate makes the totals that include it unavailable.

### Saving and sharing

Records are saved in `billing.json` in the app's data folder. A damaged file, or one from a newer version, is left as it is and nothing is saved until it can be read.

With a [Hub](shared-data.md), the app asks once for each Hub: **Share the list** or **Keep it on this device**. Sharing lets every device with the Hub's secret read and change plans, prices, dates, notes and account names. Records that differ from the shared list are set aside for you to add or discard. Typed balances stay on this computer.

## How it works

```mermaid
flowchart LR
  F["billing.json"] --> B["Billing"]
  U["Usage and prices"] --> O["Overview"]
  B --> O
  O --> V["Dashboard, Home<br/>and Limits card"]
  B --> S["Shared list"]
  S --> H["Hub"]
```

1. `Billing::open` reads `billing.json`, or imports the two older files.
2. `Billing::overview` combines the records with this month's usage and the display rates.
3. The views draw from that one overview.
4. A change goes to the Hub when you share the list, and is kept once the Hub confirms it.

### Code preview

From [`src/windows/billing/shared.rs`](../../src/windows/billing/shared.rs):

```rust
        if !link.hub.is_empty() && self.may_share(&link.hub) != Some(true) {
            // Nothing is sent or read before a yes. The list here goes on as without a Hub.
            unshared = Some(std::mem::take(&mut link).hub);
        }
```

This keeps the list local until you say yes for that Hub.

From [`src/windows/subscriptions.rs`](../../src/windows/subscriptions.rs):

```rust
    /// What this record costs in the month of `today`: a plan's monthly share, or the top-ups made.
    pub(super) fn monthly_usd(&self, today: NaiveDate, rates: BillingRates) -> f64 {
        match self.status(today) {
            Status::TopUp => usd(rates, self.topped_up_in_month(today), &self.terms.currency),
            Status::Active | Status::Cancelling => {
                self.current(today).map_or(0.0, |plan| plan.monthly(rates))
            }
            Status::Scheduled | Status::Ended => 0.0,
        }
    }
```

A yearly plan therefore counts as one twelfth each month.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/subscriptions.rs`](../../src/windows/subscriptions.rs) | Records, plans and renewal rules | `Record` |
| [`src/windows/top_ups.rs`](../../src/windows/top_ups.rs) | Ledgers and balances | `balance` |
| [`src/windows/billing.rs`](../../src/windows/billing.rs) | Reading, saving and the views' entry points | `Billing` |
| [`src/windows/billing/shared.rs`](../../src/windows/billing/shared.rs) | The list shared through a Hub | `ask_to_share` |
| [`src/windows/billing_editor.rs`](../../src/windows/billing_editor.rs) | Add and edit forms | `paid_to_date` |
| [`src/windows/billing_summary.rs`](../../src/windows/billing_summary.rs) | Totals, filters and sorting | `Sort` |
| [`src/windows/billing_history.rs`](../../src/windows/billing_history.rs) | Monthly spend chart | `Range` |
| [`src/hub/subscriptions.rs`](../../src/hub/subscriptions.rs) | The Hub's copy, `hub-subscriptions.json` | `FILE` |

## Limits

- Usage doesn't say which account made it, so accounts of a service share the multiple.
- Usage value is an estimate at API prices, not an amount you owe.
- Saving to a shared list needs the Hub to be reachable.

## More

Related: [Dashboard](dashboard.md), [Limits](limits.md), [Display currency](display-currency.md), [Shared data](shared-data.md), [Model pricing](model-pricing.md)

Older notes: [WINDOWS_SUBSCRIPTIONS.md](../WINDOWS_SUBSCRIPTIONS.md), [WINDOWS_TOP_UPS.md](../WINDOWS_TOP_UPS.md)
