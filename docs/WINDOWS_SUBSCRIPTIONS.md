# Subscriptions on Windows

The **Subscriptions** tab of the Dashboard and **Home → Subscriptions** show what each AI service costs and what its usage would have cost at API prices. **Settings → Subscriptions** lists the same records under their services. Click one to change or delete it, or choose **+** beside a service to add another account.

## Services

Each service has a card with its accounts, records, the total paid to date and its monthly cost. A bar compares that cost with the service’s usage this month, as in “Pays $20 · usage worth $50” and 2.5×. The usage amount is the one the Dashboard shows for the same tools and month. When some models have no price, the amount says “(partial)” and the multiple starts with ≥.

Every record has a row with its price, its next charge or end date, and a ring for the days left in the cycle. For top-ups the ring shows how much of the last recorded balance is left. Ended records fold away under their count. A plan with an end date ends on that day, even if it was set to renew. The filters are **All**, **Active**, **Top-ups**, **Unbound** and **Ended**, and a filter without records is hidden. Sort by cost, next charge or name.

The figures above the services are the monthly spend, the amounts paid this year and to date, and this year’s usage at API prices with its multiple. Usage from before a service’s first payment is left out of the year. When an amount is converted with a rate that comes with the app rather than a downloaded one or your own, the total says so.

## In the main window

**Home → Subscriptions** has the same records in a narrow page. The total stays at the top, and **MONTH**, **YEAR** and **TOTAL** choose between the monthly spend, the amounts paid this year and everything paid so far. A bar below shows which services it goes to. The page then lists the next three payments, a card for each service and the spend of the last twelve months. Point at a month to see its amount.

The usage at API prices follows the chosen range. For **TOTAL** it only appears when the first payment was this year, because earlier usage isn’t kept by service.

## On the Limits page

Point at the name of an account under **Limits** to see the record bound to it: the price, the next charge or the last day with the days left, how long you have had the plan, what it cost to date and your note. A plan and a top-up ledger of one account share the card. An account without a record has no card.

Below that are the service’s usage this month at API prices and its multiple. Usage doesn’t say which account made it, so with several accounts these two lines are in the card of the service’s own name, beside what all of its records cost in a month.

## Adding and editing

**Add subscription** opens a list of services in the Dashboard’s drawer. Select a record to see its plan, next charge and history there, and **Edit** to change it. In the main window and in **Settings → Subscriptions** the same steps open in a sheet from the bottom. Use Escape or **×** to close either editor, or pull down the handle on the bottom sheet. A click beside the Dashboard form leaves it open. Leaving a form with changes asks **Discard changes?** first, and closing the Dashboard keeps the form for the next time. Choose **Custom** for anything else and give it a name and a color. Every record of a custom service shares its color.

A plan has a price in its billing currency, a cycle of 1–24 months or years and the date of its first charge. Type a date or choose **Pick a date** for a small calendar. A date under **Next charge** moves that renewal, and later renewals follow the moved date. Clear it to go back to the automatic date. Moves saved as one-off by an earlier version still change only that renewal. On a January 31 plan in a short year, a saved one-off move to February 25 replaces February 28 and the next charge is March 31.

**Switch plan** ends the current plan today and starts a new one. **Add an earlier plan** records what came before. **Remove this plan** takes a switch back and restores the earlier renewal date. **Stop renewing** keeps the plan until the next charge would have been due, and **Resume** undoes that.

A record can be bound to an account or carry a name of its own. Each account shows the name you gave it, or its service, with the plan it last reported. Choosing one fills in that plan as long as you haven’t typed another name. The list has every account with a reading or a saved credential under **AI Tool Limits**, the account Codex is signed in to, and accounts from other saved records. A record keeps the account’s key. When the provider gives none, the app makes one from the random number of the saved account. The record never keeps the name you gave the account or the email address the app shows beside it, because other devices can read a shared list and a key could be typed as a name. An earlier version did keep that name. Such a record still finds its account, and the name leaves it with the next change to the list and before the list goes to a new Hub. A name that belongs to no account of this computer stays in a list that is already shared, because another device can have written it. An account that nothing tells from the others is offered only when it is the only one of its service. One account holds one plan and one top-up ledger.

Delete asks for a second click within four seconds and ignores a double-click. If the list changes elsewhere while a form is open, the form keeps what was typed and says why it was not saved.

Use **Top-ups** for single payments and balances. [Top-ups and usage value](WINDOWS_TOP_UPS.md)

## Chart and calendar

**Monthly avg** spreads each plan over its cycle, and **Billed** shows charges on the day they were made. Both include top-ups. The chart covers six months, twelve months or everything, and a dot marks a month in which a plan changed. The calendar marks charges, top-ups and end dates with the service’s tile. Select a day to list its entries, or select it again to return to the upcoming renewals.

## Currencies

Amounts are stored as whole hundredths in their own currency. Totals convert each amount with the app’s display rates before adding it. If a record uses a currency the app has no rate for, the totals it belongs to read “Unavailable”.

## One list on every device

When the app is connected to a Hub, or runs one, all its devices can share one list. The app asks once for each Hub before it sends or reads anything. **Share the list** lets every device with the Hub’s secret read and change the plans, prices, dates, notes and account names. **Keep it on this device** leaves the list here, where it can be edited as without a Hub, and the Subscriptions page keeps **Share the list** for later. A Hub that already shared the list before this version isn’t asked about again. Javis shares the list as soon as it connects, and I changed that on purpose.

The first device to connect fills an empty Hub with its own records. If the Hub already has a list, records that are only on this computer or differ are set aside. You can then choose **Add them to the shared list** or **Discard**. They wait separately for each Hub. The list of an earlier Hub, or one that a Hub has lost, is set aside in the same way, so this computer never drops its last copy.

A change is saved once the Hub confirms it. If another device changed the list first, the app shows the newer list and keeps what you typed. While the Hub can’t be reached, the last confirmed list stays visible, but a change can’t be saved. What you typed stays in the editor so you can save it once the Hub is back. Balances you note under a top-up stay on this computer because the shared format has no place for them.

A connected Hub comes before the one this app runs. Saving needs a Hub that supports version 2 of the shared list. Javis has it since v0.113.0, and an app from before that can’t change the list on a Rust Hub.

I ran the subscription client of Javis v0.113.0 against the standalone Rust Hub. The stored records, conflicts and later versions were the same as with its own rules. [Client replay](../benchmarks/hub_subscriptions.py)

## Saved files

Plans and top-ups are kept in `billing.json`, in the document format Javis v0.109.0 shares through a Hub. Fields this version doesn’t know, such as a custom icon, are saved again unchanged.

Earlier versions kept them in `subscriptions.json` and `top-ups.json`. The app reads those files until the first change is saved, and never edits or deletes them. A new file is read back after it is written, and is taken away again if it doesn’t match.

If a file is damaged or comes from a newer version, the app leaves it as it is and refuses to save until it can be read. When only one of the two older files is damaged, the records in the other are still shown.

The copy of a shared list is in `billing.json` too, with the records that were set aside and the answer for each Hub. An answer that doesn’t confirm a whole list never replaces it. A Hub keeps its list in `hub-subscriptions.json`.

## Checks

I ran generated plans, plan switches and top-ups through the rules of Javis v0.109.0 and this app. Their renewals, end dates, cycles, charges, monthly history and totals were the same.

I also replayed a release build with generated records against the rules of Javis v0.109.0. It covered reading the older files, short months, leap years, moved renewals, end dates, invalid records, files changed or damaged by something else, and a restart. The dates and monthly totals matched in every case. [Replay script](../benchmarks/windows_subscriptions.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_subscriptions_results.json)

[Javis renewal rules](https://github.com/Javis603/token-monitor/blob/v0.109.0/src/shared/subscriptionDisplay.js)
