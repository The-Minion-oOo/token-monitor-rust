# Top-ups and usage value on Windows

Open **Home → Top-ups** or **Settings → Subscriptions → Open top-ups and balances**. Settings also lists each account with top-ups, its total this month, and the last date. **Edit top-ups** opens the ledger. Add a dated payment with the tool, account label and billing currency. Use **Record balance** to save an amount you observed, including zero. The ledger groups payments and observations by tool, account label and currency and shows the observation date beside the latest balance.

Codex’s App Server can also report credits. Open **Codex limits** to see its current number of credits or **Unlimited**. Credits are displayed in provider units. Manually recorded balances appear in their original currency on the ledger.

## Usage value

The comparison uses each tool’s estimated API cost for the current calendar month. It divides that estimate by the tool’s active monthly plan equivalent plus its top-ups recorded this month. The comparison is per provider because local usage totals are available for Codex and Claude Code as tools. It uses the app’s display currency rates to compare amounts entered in different currencies. A missing, stale, or partly priced usage report makes the comparison unavailable for the affected provider.

In a generated example, a $40 monthly plan and a $20 top-up make a $60 denominator. With $150 in equivalent API usage, the comparison is 2.5×. A payment from a previous month stays in the ledger total and drops out of this comparison.

## Windows replay

I checked the ledger total, monthly top-ups, and value calculation against Javis v0.108.0. The replay also checks an observed zero balance, multiple currencies for one account, rollover, incomplete pricing, a failed scan, restart, and Codex balances of 12.5 credits and Unlimited. [Javis reference calculations](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/subscriptionDisplay.js) · [Replay script](../benchmarks/windows_top_ups.py) · [Raw results](../benchmarks/windows_top_ups_results.json)
