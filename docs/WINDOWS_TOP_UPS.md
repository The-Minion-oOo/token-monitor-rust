# Top-ups and usage value on Windows

Open **Home → Top-ups**, or choose **Top-ups** when adding a record on the Dashboard’s **Subscriptions** tab. Settings lists each ledger with its total this month and the last date. Click it to change its entries there.

A top-up has a date and the amount paid. **Credited** is optional, for services that add a different amount or use another currency. **Balance left** saves an amount you observed on that date, including zero. Something typed but not added yet is included when you save. A top-up dated ahead already counts in the total and in its month, as in Javis. A balance dated ahead counts from its date.

A ledger bound to an account under **AI Tool Limits** takes the balance the provider reports, so you don’t have to type it. This also works for an account of another device on the Hub. The balance is in the provider’s currency, and points or credits without a currency don’t count. The card over the account’s name on the Limits page shows it with the spend per day and the day it runs out. An account that has only money and no quota starts a new record as **Top-ups** when you choose it. All of this is worked out on this computer.

Without a reported balance the last one you typed counts. The row shows that balance and the share of the credited money that is left. From the pace since the first top-up it also estimates when the balance runs out. Credits in another currency are converted for that estimate. A later top-up adds to the balance, so the row leaves the old balance out until you record a new one. A date that has passed isn’t shown.

Codex’s App Server can also report credits. Open the Codex row on the **Limits** page to see its current number of credits or **Unlimited**. Credits are displayed in provider units. Balances you record stay in the ledger’s own currency.

## Usage value

A service’s multiple divides its estimated API cost this calendar month by the monthly share of its active plans plus the top-ups made this month. Local usage counts for the whole service, so accounts of one service share a multiple. Amounts in different currencies are converted with the app’s display rates.

The comparison disappears while this month’s usage is missing or stale. If only some models have no price, the usage amount is marked as partial and the multiple as a minimum.

In a generated example, a $40 monthly plan and a $20 top-up add up to $60. With $150 in equivalent API usage, the comparison is 2.5×. A payment from a previous month stays in the ledger total and drops out of this comparison.

## Windows replay

I replayed a release build with generated usage. Its ledger total, monthly top-ups, usage multiple and Codex credits matched the rules of Javis v0.109.0. The replay also covered a zero balance, several currencies, the next month, incomplete pricing, a failed scan, a restart, and Codex balances of 12.5 credits and Unlimited. [Replay script](../benchmarks/windows_top_ups.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_top_ups_results.json)

[Javis reference calculations](https://github.com/Javis603/token-monitor/blob/v0.109.0/src/shared/subscriptionDisplay.js)
