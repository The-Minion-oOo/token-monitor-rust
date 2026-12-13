# Cursor account exports on Windows

Cursor IDE, Cursor CLI and Grok Bot usage come from local account exports. The default folder is `~/.config/tokscale/cursor-cache/`. An explicit `TOKSCALE_CONFIG_DIR` selects its `cursor-cache/` subfolder. To see which folder is in use, open **Settings → Collection** and hover over **Cursor account exports**.

The scanner reads `usage.json` or `usage.csv` and named exports such as `usage.my-account.json`. A JSON export takes precedence over a CSV with the same name. Archived copies and backup exports stay out of the live totals. Save updates to the same export file so repeated event IDs can be reconciled together. [Reference provider notes](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/cursor.md)

Cursor keeps its usage grouped by export folder in retained history. Changing folders keeps the other providers’ history and shows the Cursor history from the selected folder. A second set of exports in the Rust scanner cache pauses Cursor collection and leaves both sets of files intact. A conflict found at startup shows up in collection settings. Restart the app after resolving a startup conflict.

The JSON `default` and CSV `auto` labels count toward the same Cursor Auto model. Grok Bot sessions are searchable by name and remain part of Cursor’s provider totals. Account sign-in and quota checks are tracked separately. [Coverage matrix](PROVIDER_COVERAGE.md)

## Windows replay

I ran the same generated JSON and CSV files through the Windows build and Javis v0.108.0’s usage normalization. Both used the pinned Tokscale scanner. The fixture checks repeated events, a larger update to an existing event, two Grok Bot identity formats, separate account files, and the comma-containing override folder.

| Fixture observation | Tokens | Export cost |
| --- | ---: | ---: |
| Today after the first read | 42 | $0.25 |
| Today after replacing an export | 57 | $0.40 |
| Today after restarting Rust | 57 | $0.40 |

Rust retained the 12 prior-day tokens and found both Grok Bot sessions. The one live export write appeared in the Rust Hub in 4.64 seconds. The replay also checked pausing Cursor when a second export folder appears while the app is running and resuming after the test export is removed. [Replay script](../benchmarks/windows_cursor_exports.py) · [Raw results](../benchmarks/windows_cursor_exports_results.json)
