# Subscription plans and renewals on Windows

Open **Settings → Subscriptions** to add, edit, and delete plans in the section itself, or use **Home → Subscriptions** for the full page. Add a Codex or Claude Code plan, enter an account, and save the price in its billing currency. The account name keeps plans for different accounts separate in this list.

The section header shows how many plans and top-up accounts are active and what they cost this month. **Total** adds this month’s top-ups to the monthly share of each active plan.

Enter the date you were first charged under **First charge**. It is the billing anchor. Plans can recur every 1–24 months or years. A date under **Next charge** replaces the nearest renewal, including a renewal later than the moved date. Turn on **Use this date for later renewals** to anchor future charges to the moved date. Saved one-off moves keep their original billing anchor for later renewals. On a January 31 plan in a short year, a saved move to February 25 replaces February 28 and the next charge is March 31.

The separate Dashboard’s **Subscriptions** tab shows charges, top-ups, and upcoming coverage ends on the payment calendar. Select a marked date to see its entries. Select the date again to return to the upcoming list.

The spend chart has six-month, twelve-month and All ranges. **Cashflow** shows recorded top-ups and charges already paid. **Amortized** shows the monthly equivalent of plans that covered any part of the month, plus top-ups.

When **Auto-renews** is off, enter the date coverage ends under **Valid until**. With the end date blank, coverage ends after the first billing period. An ended plan still appears in the list. The monthly equivalent includes active plans and uses the existing display currency rates. Each row keeps its original billing price and currency.

Use **Edit** to update a plan. In Settings, **Delete** asks for a second click within four seconds and ignores a double-click. An open form keeps what you typed when you hide the window or choose Settings again. The tray icon opens the window at that form instead of Home. Closing the section or going to another page closes the form. On the full page, **Remove** asks for confirmation with the provider and account. If the saved file changes while you edit, the app keeps the draft and asks you to reload the saved plans before trying again.

Use **Top-ups** for individual payments, observed balances and the monthly usage value comparison. [Top-ups and usage value](WINDOWS_TOP_UPS.md)

## Windows replay

I checked the same generated plans with Javis v0.108.0 and the Rust Windows build. Monthly, quarterly and annual dates agreed, including the end of February, leap day, a temporary date override and a cancelled plan’s coverage boundary. The replay reopened the app and found the edited USD price and the original HKD price. It also rejected a duplicate, an invalid date, a fractional JPY charge, and writes over externally changed or unreadable plan files.

| Scenario | Verified result |
| --- | --- |
| Monthly plan starting January 31 | February 28, 2026, then March 31 |
| Annual plan starting February 29 | February 29, 2028, when leap day returns |
| Cancelled plan on its end date | Drops out of the monthly equivalent |
| Saved annual plan after restart | $239.99 USD |
| Saved quarterly plan after restart | HK$900.00 HKD |

[Javis renewal rules](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/subscriptionDisplay.js) · [Replay script](../benchmarks/windows_subscriptions.py) · [Raw results](../benchmarks/windows_subscriptions_results.json)
