# IDE and extension usage on Windows

Windows usage now includes GitHub Copilot, Cline, Kilo, Zed, Kiro and Antigravity when Tokscale finds their local data. Kilo CLI and Kilo Code share one tool row. Antigravity’s cached IDE usage, CLI and extension share one row. Pricing evidence stays tied to the scanner source that reported it.

| Tool | Local inputs checked |
| --- | --- |
| GitHub Copilot | CLI OTel spans and VS Code chat sessions, including duplicate copies |
| Cline | VS Code task logs and Cline CLI session data |
| Kilo | CLI database and the Kilo Code extension’s task logs |
| Zed | A hosted thread in the SQLite database at the XDG data path, alongside an external thread |
| Kiro | CLI sessions and IDE global storage |
| Antigravity | Cached IDE usage and the CLI and extension conversation databases |

Tokscale 4.27.1 reads GitHub Copilot from `COPILOT_HOME` too, and Antigravity Insiders, ACP and conversations that only have a transcript. It reports Copilot's reasoning apart from the output when a session proves that the output contained it. The app adds the two again. Where nothing proves it, the reasoning can count twice, once in the output and once by itself. Tokscale's own total does the same. That can happen in these cases:

- Copilot's OTel files, which don't say whether the output contains the reasoning.
- Chats in VS Code, where the reasoning is added up from the tool rounds and stands beside the output of the whole reply.
- Sessions whose log was shortened or doesn't agree with their database entry, so Tokscale can't tell for the rest.

Kiro IDE global storage refreshes with the collection interval. Kiro’s session and SQLite paths are watched separately. Antigravity reads an existing IDE cache alongside local conversation databases. The archive keys those totals to the selected source. The [editor itself](#sessions-from-the-antigravity-editor) can be asked for more. I haven’t tried that with a real editor yet. [Coverage matrix](PROVIDER_COVERAGE.md) · [Antigravity source notes](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/antigravity.md)

## Sessions from the Antigravity editor

Some sessions of the Antigravity editor are in files only it can read. Turn on **Settings → Collection → Antigravity usage → Ask the Antigravity editor for its sessions** to count them too. It is off until you turn it on.

The scanner then asks the running editor on this computer, and nothing goes to the internet. It keeps a copy of the usage in its Antigravity cache, which Javis’s app uses as well. The app looks every five minutes and asks only when a conversation changed. While the editor is closed, it waits longer each time, up to an hour. A refresh asks at once.

The editor has no official way for this. The scanner uses the local service that the editor runs for itself, so an update of the editor can end it. I tested the switch and its timing with a stand-in for the scanner, and not with a real editor.

## Windows replay

I used the same generated data and Tokscale binary for Rust and Javis v0.108.0’s usage normalization. The replay used different Windows home and profile folders. It matched all nine scanner IDs, the six tool totals, and their output, cache and model counts.

| Tool | Today tokens |
| --- | ---: |
| GitHub Copilot | 122 |
| Cline | 176 |
| Kilo | 283 |
| Zed | 63 |
| Kiro | 104 |
| Antigravity | 23,218 |

Kilo reported $0.12 of cost and 155 unpriced tokens in this offline setup. Kiro’s IDE record contributes 12 tokens estimated by the scanner. The replay kept Cline’s 20 prior-day tokens, found both Kilo sessions in search, and picked up a 22-token Cline update. One file write reached the Rust Hub after 4.69 seconds. [Replay script](../benchmarks/windows_ide_sources.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_ide_sources_results.json)

The database and Cursor replays also passed on this build. I repeated the 3,160-session Codex and Claude Code fixture with two fresh starts, two existing-profile starts and four live updates. All Today and history totals matched that fixture. The median was 3.49 seconds for fresh startup, 0.23 seconds for existing profiles and 1.93 seconds for live updates. [Legacy fixture run data](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_ide_legacy_rust_results.json)
