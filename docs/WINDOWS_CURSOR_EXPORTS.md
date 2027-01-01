# Cursor usage on Windows

Cursor IDE, Cursor CLI and Grok Bot usage come from one of two sources. Choose it in **Settings → Collection → Cursor usage**. **Account exports** is the default and reads export files on this computer. **Sync with Cursor** asks Cursor for the usage. Only the chosen source counts, so the same usage is never added twice.

## Account exports

The default folder is `~/.config/tokscale/cursor-cache/`. An explicit `TOKSCALE_CONFIG_DIR` selects its `cursor-cache/` subfolder. To see which folder is in use, open **Settings → Collection** and hover over **Cursor account exports**.

The scanner reads `usage.json` or `usage.csv` and named exports such as `usage.my-account.json`. A JSON export takes precedence over a CSV with the same name. Archived copies and backup exports stay out of the live totals. Save updates to the same export file so repeated event IDs can be reconciled together. [Reference provider notes](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/cursor.md)

Cursor keeps its usage grouped by export folder in retained history. Changing folders keeps the other providers’ history and shows the Cursor history from the selected folder. A second set of exports in the Rust scanner cache pauses Cursor collection for both sources and leaves both sets of files intact. A conflict found at startup shows up in collection settings. Restart the app after resolving a startup conflict.

The JSON `default` and CSV `auto` labels count toward the same Cursor Auto model. Grok Bot sessions are searchable by name and remain part of Cursor’s provider totals. Account sign-in and quota checks are tracked separately. [Coverage matrix](PROVIDER_COVERAGE.md)

## Sync with Cursor

Since October 1, 2026, Cursor reports billing usage in a new place. The sync reads it from there. It is off by default and has a switch of its own, **Ask Cursor for usage**. Checking Cursor’s limits doesn’t turn it on.

It uses the session token that is saved for Cursor under **AI Tool Limits**, so there is no second place to paste it. **A session token gives access to the whole Cursor account, not only to usage.**

- **What is sent where.** While the switch is on, the bundled Tokscale scanner sends the token to Cursor and asks for the billing usage since October 1, 2026. Until Cursor has that for the account, it also asks for the older usage list. It goes through the proxy of the app.
- **How often.** By itself at most once an hour for each account, also after a restart. After failures the pause grows to 2, 4, 8, 16 and then 24 hours. **Refresh** asks at once, and so does a new token. If Cursor refuses a token, the app doesn’t send it again until you save a new one.
- **Where the token is.** It is saved encrypted for your Windows account, like the other sign-ins. The scanner can only read a sign-in from a plain file. The app writes that file into a temporary folder that only your Windows account can open, and deletes the folder when the sync ends, also after an error. If the app crashes, the next start deletes it. The token is never in a log, in the arguments of a program or in its environment.
- **What the scanner can’t use.** It runs with an empty home folder and `--stored-only`. It doesn’t read the sign-in of Cursor’s own programs or the cookies of a browser.
- **Incomplete usage.** Cursor can need several syncs to hand over everything. Until then, the card says **Partly synced**, and the usage so far counts.
- **Several accounts.** Each saved sign-in is synced by itself. An account that is saved twice is asked for once.

Removing a token under **AI Tool Limits** ends a running sync and keeps the synced usage. The other accounts stay signed in and are asked again right away. **Delete synced usage** deletes it and turns the sync off. Days in the retained history stay on this computer without counting, until you choose **Clear retained data**.

There is no sign-in through the browser. In Javis it uses the client ID of Cursor’s own programs at an internal address, so I left it out on purpose.

My tests use a small stand-in program for the scanner and never contact Cursor. I haven’t tried the sync with a real account yet.

## Windows replay

I ran the same generated JSON and CSV files through the Windows build and Javis v0.108.0’s usage normalization. Both used the pinned Tokscale scanner. The fixture checks repeated events, a larger update to an existing event, two Grok Bot identity formats, separate account files, and the comma-containing override folder.

| Fixture observation | Tokens | Export cost |
| --- | ---: | ---: |
| Today after the first read | 42 | $0.25 |
| Today after replacing an export | 57 | $0.40 |
| Today after restarting Rust | 57 | $0.40 |

Rust retained the 12 prior-day tokens and found both Grok Bot sessions. The one live export write appeared in the Rust Hub in 4.64 seconds. The replay also checked pausing Cursor when a second export folder appears while the app is running and resuming after the test export is removed. [Replay script](../benchmarks/windows_cursor_exports.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_cursor_exports_results.json)
