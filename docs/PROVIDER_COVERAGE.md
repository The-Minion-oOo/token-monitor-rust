# Tool and provider coverage

This is the development matrix for milestone 11. Usage, limits, and session details are separate checks. A row can have more than one implementation step because metered usage and account allowances come from different sources.

The reference is Javis’s v0.108.0 at `ef5387ae6b5f3fb0a00cbf2343cf9f18bdf1d7d4`. Its published matrix has 56 rows, with 44 usage rows, 34 limits rows and 10 session-detail rows. Twelve rows cover limits alone. The source catalogs register 45 usage IDs and 35 limits IDs. Qoder and Qoder CN share a usage row. Z.ai and GLM Team share the ZCode / GLM limits row. [Reference matrix](https://github.com/Javis603/token-monitor/blob/v0.108.0/README.md#supported-tools-in-detail) · [Usage catalog](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/clientCatalog.js) · [Limits catalog](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/limits/providers.js)

Rust registers all 45 usage IDs. The Windows fixtures cover 44 usage rows, 10 session-detail rows and 19 of the 34 quota rows. The 15 open quota rows represent 16 limits IDs. These counts cover generated inputs. Live accounts, alternate sign-in methods and other host paths still need separate checks. [Provider acceptance issue](https://github.com/The-Minion-oOo/token-monitor-rust/issues/112)

## Usage and session sources

The IDs come from the reference catalogs. The Details column follows the published session-details flag. Session titles or list metadata can be available without turn details. The Windows evidence column links to the fixture for the indicated capability or to the open quota connection. Each report describes which inputs were exercised and where the two apps differ. [Host discovery](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/clientSources.js) · [Session detail resolver](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/sessionDetailResolver.js)

| Tool | Primary usage source | Usage IDs | Limits IDs | Details | Checklist step | Windows evidence |
| --- | --- | --- | --- | --- | --- | --- |
| Claude Code | `~/.claude/projects/` and `~/.claude/transcripts/` | `claude` | `claude` | Yes | 7.5, 10.2 | [Usage](WINDOWS_SESSION_DETAILS.md) · [Turns](WINDOWS_SESSION_DETAILS.md) · [Limits](WINDOWS_CLAUDE_LIMITS.md) |
| Codex | `~/.codex/sessions/` and `~/.codex/archived_sessions/` | `codex` | `codex` | Yes | 7.5, 10.1 | [Usage](WINDOWS_SESSION_DETAILS.md) · [Turns](WINDOWS_SESSION_DETAILS.md) · [Limits](WINDOWS_CODEX_LIMITS.md) |
| OpenCode | `~/.local/share/opencode/` SQLite and `storage/message/` | `opencode` | `opencode` | Yes | 11.2, 11.11 | [Usage](WINDOWS_DATABASE_SOURCES.md) · [Turns](WINDOWS_DATABASE_SOURCES.md) · [Limits](WINDOWS_TOOL_QUOTAS.md) |
| Hermes Agent | `~/.hermes/state.db` | `hermes` | — | — | 11.2 | [Usage](WINDOWS_DATABASE_SOURCES.md) |
| OpenClaw | `~/.openclaw/agents/` | `openclaw` | — | — | 11.6 | [Usage](WINDOWS_AGENT_SESSIONS.md) |
| Cursor IDE / Cursor CLI / Grok Bot | Tokscale account exports under `~/.config/tokscale/cursor-cache/` | `cursor` | `cursor` | — | 11.3, 11.11 | [Usage](WINDOWS_CURSOR_EXPORTS.md) · [Limits open](WINDOWS_TOOL_QUOTAS.md#account-work-still-open) |
| Antigravity | Antigravity, IDE, backup and CLI conversation directories under `~/.gemini/` | `antigravity` | `antigravity` | — | 11.4, 11.11 | [Usage](WINDOWS_IDE_SOURCES.md) · [Limits](WINDOWS_TOOL_QUOTAS.md) |
| Gemini CLI | `~/.gemini/tmp/` | `gemini` | — | — | 11.5 | [Usage](WINDOWS_CLI_SOURCES.md) |
| Cline | VS Code `saoudrizwan.claude-dev/tasks/` and `~/.cline/data/sessions/` | `cline` | `cline` | — | 11.4, 11.11 | [Usage](WINDOWS_IDE_SOURCES.md) · [Limits open](WINDOWS_TOOL_QUOTAS.md#account-work-still-open) |
| Amp | `~/.local/share/amp/threads/` | `amp` | — | — | 11.5 | [Usage](WINDOWS_CLI_SOURCES.md) |
| Factory Droid | `~/.factory/sessions/` | `droid` | `factory` | — | 11.5, 11.11 | [Usage](WINDOWS_CLI_SOURCES.md) · [Limits](WINDOWS_TOOL_QUOTAS.md) |
| Kimi CLI / Kimi Code / Kimi Work | `~/.kimi/sessions/`, `~/.kimi-code/sessions/` and platform app data `kimi-desktop/` | `kimi` | `kimi` | — | 11.5, 11.11 | [Usage](WINDOWS_CLI_SOURCES.md) · [Limits open](WINDOWS_TOOL_QUOTAS.md#account-work-still-open) |
| Qwen CLI | `~/.qwen/projects/` | `qwen` | — | — | 11.5 | [Usage](WINDOWS_CLI_SOURCES.md) |
| Grok Build | `~/.grok/sessions/` and `~/.grok/logs/unified.jsonl` | `grok` | `grok` | — | 11.5, 11.11 | [Usage](WINDOWS_CLI_SOURCES.md) · [Limits open](WINDOWS_TOOL_QUOTAS.md#account-work-still-open) |
| GitHub Copilot | VS Code `workspaceStorage/*/chatSessions/`, `~/.copilot/otel/`, `data.db` and `session-store.db` | `copilot` | `copilot` | — | 11.4, 11.11 | [Usage](WINDOWS_IDE_SOURCES.md) · [Limits open](WINDOWS_TOOL_QUOTAS.md#account-work-still-open) |
| Pi | `~/.pi/agent/sessions/` | `pi` | — | Yes | 11.6 | [Usage](WINDOWS_AGENT_SESSIONS.md) · [Turns](WINDOWS_AGENT_SESSIONS.md) |
| Oh My Pi | `~/.omp/agent/sessions/` | `omp` | — | Yes | 11.6 | [Usage](WINDOWS_AGENT_SESSIONS.md) · [Turns](WINDOWS_AGENT_SESSIONS.md) |
| OmO Native | `~/.omo/agent/sessions/`, `~/.senpi/agent/sessions/` and user or project `.omo/senpi-task/children/` | `senpi` | — | Yes | 11.6 | [Usage](WINDOWS_AGENT_SESSIONS.md) · [Turns](WINDOWS_AGENT_SESSIONS.md) |
| Goose | `~/.local/share/goose/sessions/sessions.db` | `goose` | — | — | 11.2 | [Usage](WINDOWS_DATABASE_SOURCES.md) |
| Zed | `~/.local/share/zed/threads/threads.db` | `zed` | `zed` | — | 11.4, 11.11 | [Usage](WINDOWS_IDE_SOURCES.md) · [Limits open](WINDOWS_TOOL_QUOTAS.md#account-work-still-open) |
| Kilo | `~/.local/share/kilo/kilo.db` and VS Code `kilocode.kilo-code/tasks/` | `kilo` | — | — | 11.4 | [Usage](WINDOWS_IDE_SOURCES.md) |
| Command Code | `~/.commandcode/projects/**/*.jsonl` with recorded v3 usage and estimates for legacy logs | `commandcode` | `commandcode` | — | 11.9, 11.11 | [Usage](WINDOWS_CLI_ARCHIVES.md) · [Limits open](WINDOWS_TOOL_QUOTAS.md#account-work-still-open) |
| MiMo Code / MiMo Desktop | `~/.local/share/mimocode/mimocode.db` | `mimo` | `mimo` | — | 11.7, 11.11 | [Usage](WINDOWS_DESKTOP_SOURCES.md) · [Limits open](WINDOWS_TOOL_QUOTAS.md#account-work-still-open) |
| Muse / Muse Code | `~/.local/share/muse/sessions/` | `muse` | `muse` | — | 11.7, 11.11 | [Usage](WINDOWS_DESKTOP_SOURCES.md) · [Limits](WINDOWS_TOOL_QUOTAS.md) |
| ZCode / GLM | `~/.zcode/projects/` and `~/.zcode/cli/db/db.sqlite` | `zcode` | `zai`, `zaiteam` | — | 11.8, 11.11 | [Usage](WINDOWS_REGIONAL_SOURCES.md) · [Limits open](WINDOWS_TOOL_QUOTAS.md#account-work-still-open) |
| Kiro | `~/.kiro/sessions/cli/`, Kiro IDE global storage and the `kiro-cli` database | `kiro` | `kiro` | — | 11.4, 11.11 | [Usage](WINDOWS_IDE_SOURCES.md) · [Limits open](WINDOWS_TOOL_QUOTAS.md#account-work-still-open) |
| CodeBuddy | `~/.codebuddy/projects/` and IDE or VS Code extension logs | `codebuddy` | — | Yes | 11.8 | [Usage](WINDOWS_REGIONAL_SOURCES.md) · [Turns](WINDOWS_REGIONAL_SOURCES.md) |
| WorkBuddy | `~/.workbuddy/projects/` and `~/.workbuddy/workbuddy.db` | `workbuddy` | `workbuddy` | Yes | 11.8, 11.11 | [Usage](WINDOWS_REGIONAL_SOURCES.md) · [Turns](WINDOWS_REGIONAL_SOURCES.md) · [Limits open](WINDOWS_TOOL_QUOTAS.md#account-work-still-open) |
| Proma | Agent and SDK sessions and projects under `~/.proma/` or `~/.proma-dev/` | `proma` | — | — | 11.8 | [Usage](WINDOWS_REGIONAL_SOURCES.md) |
| CatPaw | `catpaw-moon`, `catpaw-overseas` and `catpaw-memory-*.db` in platform app data | `catpaw` | — | — | 11.8 | [Usage](WINDOWS_REGIONAL_SOURCES.md) |
| Qoder | `~/.qoder/projects/**/*.jsonl` and `~/.qoder-cn/projects/**/*.jsonl` | `qoder`, `qodercn` | `qoder` | — | 11.8, 11.11 | [Usage](WINDOWS_REGIONAL_SOURCES.md) · [Limits open](WINDOWS_TOOL_QUOTAS.md#account-work-still-open) |
| Reasonix | Platform state folder with `stats/`, `sessions/` and `projects/*/sessions/`, under roaming app data by default on Windows | `reasonix` | — | Yes | 11.9 | [Usage](WINDOWS_CLI_ARCHIVES.md) · [Turns](WINDOWS_CLI_ARCHIVES.md) |
| DeepSeek / DeepSeek Harness | `session.jsonl` and `session.jsonl.zstd` under `~/.dsh/sessions/` | `dsh` | `deepseek` | Yes | 11.9, 11.11 | [Usage](WINDOWS_CLI_ARCHIVES.md) · [Turns](WINDOWS_CLI_ARCHIVES.md) · [Limits](WINDOWS_TOOL_QUOTAS.md) |
| Cherry Studio | `CherryStudio/Data/cherrystudio.sqlite`, `CherryStudio/Data/Agents/.claude/projects/` and legacy `CherryStudio/.claude/projects/` in app data | `cherrystudio` | — | — | 11.7 | [Usage](WINDOWS_DESKTOP_SOURCES.md) |
| LM Studio | `~/.lmstudio/server-logs/**/*.log` for metered local HTTP requests | `lmstudio` | — | — | 11.7 | [Usage](WINDOWS_DESKTOP_SOURCES.md) |
| Unsloth Studio | `~/.unsloth/studio/studio.db` for inference usage | `unsloth` | — | — | 11.7 | [Usage](WINDOWS_DESKTOP_SOURCES.md) |
| Devin CLI / Devin Desktop | `~/.local/share/devin/cli/` session files and database, and `Devin/User/acp-messages/` or `acp-events/` in app data | `devin` | `devin` | — | 11.9, 11.11 | [Usage](WINDOWS_CLI_ARCHIVES.md) · [Limits open](WINDOWS_TOOL_QUOTAS.md#account-work-still-open) |
| fx | `~/.fx/sessions/` | `fx` | — | — | 11.9 | [Usage](WINDOWS_CLI_ARCHIVES.md) |
| MiniMax / MiniMax Code | `~/.minimax/v2/sessions/` and configured MiniMax or Mavis roots | `mcode` | `minimax` | — | 11.10, 11.11 | [Usage](WINDOWS_EXTRA_CLI_SOURCES.md) · [Limits](WINDOWS_TOOL_QUOTAS.md) |
| Mistral Vibe | `$VIBE_HOME/logs/session/` or `~/.vibe/logs/session/` | `mistral` | `mistral` | — | 11.10, 11.11 | [Usage](WINDOWS_EXTRA_CLI_SOURCES.md) · [Limits open](WINDOWS_TOOL_QUOTAS.md#account-work-still-open) |
| Prime Agent | `~/.prime/agent/sessions/` and `session-artifacts/` | `prime-agent` | — | — | 11.10 | [Usage](WINDOWS_EXTRA_CLI_SOURCES.md) |
| Jcode | `~/.jcode/sessions/` | `jcode` | — | — | 11.10 | [Usage](WINDOWS_EXTRA_CLI_SOURCES.md) |
| Junie | `~/.junie/sessions/**/events.jsonl` | `junie` | — | — | 11.10 | [Usage](WINDOWS_EXTRA_CLI_SOURCES.md) |
| OpenCodeReview | `~/.opencodereview/sessions/**/*.jsonl` | `opencodereview` | — | — | 11.10 | [Usage](WINDOWS_EXTRA_CLI_SOURCES.md) |

## Limits-only sources

These registrations check an account allowance, balance, or provider estimate. Dates, reset windows, units and the documented authorization method belong in each provider’s verification. [Reference provider notes](https://github.com/Javis603/token-monitor/tree/v0.108.0/docs/providers)

Windows has fixture results for OpenRouter key and credit checks, Ollama Cloud API balances, Volcengine plan quotas through Ark CLI and New API, Sub2API and custom balance requests. [Cloud quota evidence](WINDOWS_CLOUD_QUOTAS.md)

Web and desktop account fixtures cover explicit sessions for Hark, Manus, Trae CN, StepFun, Notion AI, OpenDesign and Ollama and the Alibaba Personal plan commands. [Web quota evidence](WINDOWS_WEB_QUOTAS.md)

| Tool | Reference account source | Usage IDs | Limits IDs | Details | Checklist step | Windows evidence |
| --- | --- | --- | --- | --- | --- | --- |
| TypeSafe | Console session for billing and estimated token spend | — | `typesafe` | — | 11.13 | [Limits open](WINDOWS_WEB_QUOTAS.md#account-work-still-open) |
| OpenRouter | API key usage and authorized credits balance | — | `openrouter` | — | 11.12 | [Limits](WINDOWS_CLOUD_QUOTAS.md) |
| Volcengine | Local `arkcli` profile or explicit Ark API key or AK/SK for Coding Plan and Agent Plan quotas | — | `volcengine` | — | 11.12 | [Limits](WINDOWS_CLOUD_QUOTAS.md) |
| Ollama | Cloud API key or web session for included usage and credits | — | `ollama` | — | 11.12, 11.13 | [Limits (cloud)](WINDOWS_CLOUD_QUOTAS.md) · [Limits (web)](WINDOWS_WEB_QUOTAS.md) |
| Trae CN | Trae CN dashboard cookie or legacy IDE access token | — | `trae` | — | 11.13 | [Limits](WINDOWS_WEB_QUOTAS.md) |
| Alibaba Cloud | Bailian CLI or console cookie for Model Studio Personal or Team plan | — | `alibaba` | — | 11.13 | [Limits](WINDOWS_WEB_QUOTAS.md) |
| StepFun | Browser Oasis-Token cookie for Coding Plan or Token Plan | — | `stepfun` | — | 11.13 | [Limits](WINDOWS_WEB_QUOTAS.md) |
| Notion AI | Session and explicit workspace ID for AI allowances | — | `notion` | — | 11.13 | [Limits](WINDOWS_WEB_QUOTAS.md) |
| Manus | Desktop session on macOS and Windows or manual web session across platforms | — | `manus` | — | 11.13 | [Limits](WINDOWS_WEB_QUOTAS.md) |
| Hark | macOS desktop session or manual session cookie across platforms | — | `hark` | — | 11.13 | [Limits](WINDOWS_WEB_QUOTAS.md) |
| OpenDesign | Current workspace’s session cookie for five-hour and weekly allowances | — | `opendesign` | — | 11.13 | [Limits](WINDOWS_WEB_QUOTAS.md) |
| Third-party APIs | New API, Sub2API or compatible account preset, New API key, or custom balance URL | — | `thirdparty` | — | 11.12 | [Limits](WINDOWS_CLOUD_QUOTAS.md) |

## Platform checks

- Resolve the user and app-data roots for the host platform, including the reference’s documented overrides. CatPaw is opt-in in the reference and its desktop memory database discovery covers macOS and Windows. MiMo Desktop and WorkBuddy’s local app quota have macOS and Windows paths. Manual or managed browser methods have their own coverage. [CatPaw](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/catpaw.md) · [MiMo](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/mimo.md) · [WorkBuddy](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/workbuddy.md)
- In 11.14, check WSL separately on Windows. Reference discovery is opt-in and uses running distributions. The WSL usage marker set covers 41 of the 45 catalog IDs. Cursor, CatPaw, Reasonix and Cherry Studio have no WSL marker there. SQLite collection can require a headless agent in the distribution. The WSL session-detail fallback lists Claude Code, CodeBuddy, Codex, DeepSeek Harness, Oh My Pi, Pi, OmO Native and WorkBuddy. [WSL registration](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/clientSourceRegistration.js) · [WSL session detail](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/sessionDetailResolver.js)
- Rust has WSL2 fixture results for Codex and Claude files, mirrored-session deduplication, and a closed Hermes SQLite export. Other WSL sources, session details after a distribution stops, and a restart observed after the live replay remain open. [WSL results](WINDOWS_WSL_USAGE.md)

## Acceptance evidence

- For usage, check discovery, totals and date boundaries with representative local inputs. Replay an update, repeat a scan and remove or archive a source where supported. Check overlap between formats or host and WSL files before counting both.
- For session details, check the session list, title, grouped turns and token values from the documented inputs. Record narrower support such as titles without local turn data in its own row evidence.
- For limits, check the supported sign-in method, account separation, refresh and reset, empty allowance, and offline and authorization failures. Record which checks use fixtures, which use the reference adapter, and which use a real account.
- Keep untested host, sign-in and data combinations open. Tool quotas, desktop account sign-ins and WSL have their own open checks. [Tool quotas](https://github.com/The-Minion-oOo/token-monitor-rust/issues/104) · [Web and desktop quotas](https://github.com/The-Minion-oOo/token-monitor-rust/issues/108) · [WSL usage](https://github.com/The-Minion-oOo/token-monitor-rust/issues/110)

Run the matrix check with Python 3 and a local checkout containing the reference tag. It compares the published rows and IDs, checks their evidence links and compares the Rust usage IDs and pending quota entries. [Verification script](../scripts/check_provider_coverage.py)

```powershell
python scripts/check_provider_coverage.py "../Token Monitor Desktop/token-monitor"
```

## Windows verification run

I reran nine Windows source fixture suites, the Codex profile and Claude status-line checks, and four quota scripts against the pinned Javis source. The Rust suite had 115 passing tests and one ignored test. The replay record lists the checked scripts, reference results and build hashes. [Provider replay results](../benchmarks/windows_provider_acceptance_results.json)

I also ran the 3,160-log Codex and Claude Code benchmark on Windows build 26300, building Rust from `d1fbd92e05e33262bc389b06953b6b3c73f95116` with the pinned scanner. Across two starts per condition, Today was ready in a median 3,423.5 ms cold and 224 ms warm. Across four edits, the median update took 1,939.5 ms. Private memory was 140.4 MiB open and 143.0 MiB hidden. Hidden CPU was 18.8 CPU seconds per minute extrapolated from a five-second sample. [Large Windows run](../benchmarks/windows_provider_acceptance_legacy_rust_results.json) · [Earlier matched Windows comparison](WINDOWS_DATABASE_SOURCES.md)
