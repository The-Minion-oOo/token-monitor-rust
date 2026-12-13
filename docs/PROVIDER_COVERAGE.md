# Tool and provider coverage

This is the development matrix for milestone 11. Usage, limits, and session details are separate checks. A row can have more than one implementation step because metered usage and account allowances come from different sources.

The reference is Javis’s v0.108.0 at `ef5387ae6b5f3fb0a00cbf2343cf9f18bdf1d7d4`. Its published matrix has 56 rows, with 44 usage rows, 34 limits rows and 10 session-detail rows. Twelve rows cover limits alone. The source catalogs register 45 usage IDs and 35 limits IDs. Qoder and Qoder CN share a usage row. Z.ai and GLM Team share the ZCode / GLM limits row. [Reference matrix](https://github.com/Javis603/token-monitor/blob/v0.108.0/README.md#supported-tools-in-detail) · [Usage catalog](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/clientCatalog.js) · [Limits catalog](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/limits/providers.js)

At the start of milestone 11, Rust registers Codex and Claude Code. The Windows evidence covers local usage, searchable sessions with turn details, Codex App Server limits, and Claude Code limits captured through the status line. The other entries below record reference coverage and pending Rust work. [Session checks](WINDOWS_SESSION_DETAILS.md) · [Codex limits](WINDOWS_CODEX_LIMITS.md) · [Claude Code limits](WINDOWS_CLAUDE_LIMITS.md)

## Usage and session sources

The Windows tool quota page has fixture results for OpenCode Go, Factory Droid, DeepSeek, MiniMax Token Plan, Antigravity CLI and Muse Code CLI. Remaining integrations and live account checks are tracked separately. [Tool quota evidence](WINDOWS_TOOL_QUOTAS.md)

In the Usage and Limits columns, identifiers name the registrations in the reference. The Details column follows the published session-details flag. Session titles or list metadata can be available without turn details. The source column shows the primary local data for usage. Per-tool overrides and alternative platform paths are in the reference discovery code. [Host discovery](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/clientSources.js) · [Session detail resolver](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/sessionDetailResolver.js)

| Tool | Primary usage source | Usage IDs | Limits IDs | Details | Checklist step |
| --- | --- | --- | --- | --- | --- |
| Claude Code | `~/.claude/projects/` and `~/.claude/transcripts/` | `claude` | `claude` | Yes | 7.5, 10.2 |
| Codex | `~/.codex/sessions/` and `~/.codex/archived_sessions/` | `codex` | `codex` | Yes | 7.5, 10.1 |
| OpenCode | `~/.local/share/opencode/` SQLite and `storage/message/` | `opencode` | `opencode` | Yes | 11.2, 11.11 |
| Hermes Agent | `~/.hermes/state.db` | `hermes` | — | — | 11.2 |
| OpenClaw | `~/.openclaw/agents/` | `openclaw` | — | — | 11.6 |
| Cursor IDE / Cursor CLI / Grok Bot | Tokscale account exports under `~/.config/tokscale/cursor-cache/` | `cursor` | `cursor` | — | 11.3, 11.11 |
| Antigravity | Antigravity, IDE, backup and CLI conversation directories under `~/.gemini/` | `antigravity` | `antigravity` | — | 11.4, 11.11 |
| Gemini CLI | `~/.gemini/tmp/` | `gemini` | — | — | 11.5 |
| Cline | VS Code `saoudrizwan.claude-dev/tasks/` and `~/.cline/data/sessions/` | `cline` | `cline` | — | 11.4, 11.11 |
| Amp | `~/.local/share/amp/threads/` | `amp` | — | — | 11.5 |
| Factory Droid | `~/.factory/sessions/` | `droid` | `factory` | — | 11.5, 11.11 |
| Kimi CLI / Kimi Code / Kimi Work | `~/.kimi/sessions/`, `~/.kimi-code/sessions/` and platform app data `kimi-desktop/` | `kimi` | `kimi` | — | 11.5, 11.11 |
| Qwen CLI | `~/.qwen/projects/` | `qwen` | — | — | 11.5 |
| Grok Build | `~/.grok/sessions/` and `~/.grok/logs/unified.jsonl` | `grok` | `grok` | — | 11.5, 11.11 |
| GitHub Copilot | VS Code `workspaceStorage/*/chatSessions/`, `~/.copilot/otel/`, `data.db` and `session-store.db` | `copilot` | `copilot` | — | 11.4, 11.11 |
| Pi | `~/.pi/agent/sessions/` | `pi` | — | Yes | 11.6 |
| Oh My Pi | `~/.omp/agent/sessions/` | `omp` | — | Yes | 11.6 |
| OmO Native | `~/.omo/agent/sessions/`, `~/.senpi/agent/sessions/` and user or project `.omo/senpi-task/children/` | `senpi` | — | Yes | 11.6 |
| Goose | `~/.local/share/goose/sessions/sessions.db` | `goose` | — | — | 11.2 |
| Zed | `~/.local/share/zed/threads/threads.db` | `zed` | `zed` | — | 11.4, 11.11 |
| Kilo | `~/.local/share/kilo/kilo.db` and VS Code `kilocode.kilo-code/tasks/` | `kilo` | — | — | 11.4 |
| Command Code | `~/.commandcode/projects/**/*.jsonl` with recorded v3 usage and estimates for legacy logs | `commandcode` | `commandcode` | — | 11.9, 11.11 |
| MiMo Code / MiMo Desktop | `~/.local/share/mimocode/mimocode.db` | `mimo` | `mimo` | — | 11.7, 11.11 |
| Muse / Muse Code | `~/.local/share/muse/sessions/` | `muse` | `muse` | — | 11.7, 11.11 |
| ZCode / GLM | `~/.zcode/projects/` and `~/.zcode/cli/db/db.sqlite` | `zcode` | `zai`, `zaiteam` | — | 11.8, 11.11 |
| Kiro | `~/.kiro/sessions/cli/`, Kiro IDE global storage and the `kiro-cli` database | `kiro` | `kiro` | — | 11.4, 11.11 |
| CodeBuddy | `~/.codebuddy/projects/` and IDE or VS Code extension logs | `codebuddy` | — | Yes | 11.8 |
| WorkBuddy | `~/.workbuddy/projects/` and `~/.workbuddy/workbuddy.db` | `workbuddy` | `workbuddy` | Yes | 11.8, 11.11 |
| Proma | Agent and SDK sessions and projects under `~/.proma/` or `~/.proma-dev/` | `proma` | — | — | 11.8 |
| CatPaw | `catpaw-moon`, `catpaw-overseas` and `catpaw-memory-*.db` in platform app data | `catpaw` | — | — | 11.8 |
| Qoder | `~/.qoder/projects/**/*.jsonl` and `~/.qoder-cn/projects/**/*.jsonl` | `qoder`, `qodercn` | `qoder` | — | 11.8, 11.11 |
| Reasonix | Platform state folder with `stats/`, `sessions/` and `projects/*/sessions/`, under roaming app data by default on Windows | `reasonix` | — | Yes | 11.9 |
| DeepSeek / DeepSeek Harness | `session.jsonl` and `session.jsonl.zstd` under `~/.dsh/sessions/` | `dsh` | `deepseek` | Yes | 11.9, 11.11 |
| Cherry Studio | `CherryStudio/Data/cherrystudio.sqlite`, `CherryStudio/Data/Agents/.claude/projects/` and legacy `CherryStudio/.claude/projects/` in app data | `cherrystudio` | — | — | 11.7 |
| LM Studio | `~/.lmstudio/server-logs/**/*.log` for metered local HTTP requests | `lmstudio` | — | — | 11.7 |
| Unsloth Studio | `~/.unsloth/studio/studio.db` for inference usage | `unsloth` | — | — | 11.7 |
| Devin CLI / Devin Desktop | `~/.local/share/devin/cli/` session files and database, and `Devin/User/acp-messages/` or `acp-events/` in app data | `devin` | `devin` | — | 11.9, 11.11 |
| fx | `~/.fx/sessions/` | `fx` | — | — | 11.9 |
| MiniMax / MiniMax Code | `~/.minimax/v2/sessions/` and configured MiniMax or Mavis roots | `mcode` | `minimax` | — | 11.10, 11.11 |
| Mistral Vibe | `$VIBE_HOME/logs/session/` or `~/.vibe/logs/session/` | `mistral` | `mistral` | — | 11.10, 11.11 |
| Prime Agent | `~/.prime/agent/sessions/` and `session-artifacts/` | `prime-agent` | — | — | 11.10 |
| Jcode | `~/.jcode/sessions/` | `jcode` | — | — | 11.10 |
| Junie | `~/.junie/sessions/**/events.jsonl` | `junie` | — | — | 11.10 |
| OpenCodeReview | `~/.opencodereview/sessions/**/*.jsonl` | `opencodereview` | — | — | 11.10 |

## Limits-only sources

These registrations check an account allowance, balance, or provider estimate. Dates, reset windows, units and the documented authorization method belong in each provider’s verification. [Reference provider notes](https://github.com/Javis603/token-monitor/tree/v0.108.0/docs/providers)

Windows has fixture results for OpenRouter key and credit checks, Ollama Cloud API balances, Volcengine plan quotas through Ark CLI and New API, Sub2API and custom balance requests. [Cloud quota evidence](WINDOWS_CLOUD_QUOTAS.md)

Web and desktop account fixtures cover explicit sessions for Hark, Manus, Trae CN, StepFun, Notion AI, OpenDesign and Ollama and the Alibaba Personal plan commands. [Web quota evidence](WINDOWS_WEB_QUOTAS.md)

| Tool | Reference account source | Usage IDs | Limits IDs | Details | Checklist step |
| --- | --- | --- | --- | --- | --- |
| TypeSafe | Console session for billing and estimated token spend | — | `typesafe` | — | 11.13 |
| OpenRouter | API key usage and authorized credits balance | — | `openrouter` | — | 11.12 |
| Volcengine | Local `arkcli` profile or explicit Ark API key or AK/SK for Coding Plan and Agent Plan quotas | — | `volcengine` | — | 11.12 |
| Ollama | Cloud API key or web session for included usage and credits | — | `ollama` | — | 11.12, 11.13 |
| Trae CN | Trae CN dashboard cookie or legacy IDE access token | — | `trae` | — | 11.13 |
| Alibaba Cloud | Bailian CLI or console cookie for Model Studio Personal or Team plan | — | `alibaba` | — | 11.13 |
| StepFun | Browser Oasis-Token cookie for Coding Plan or Token Plan | — | `stepfun` | — | 11.13 |
| Notion AI | Session and explicit workspace ID for AI allowances | — | `notion` | — | 11.13 |
| Manus | Desktop session on macOS and Windows or manual web session across platforms | — | `manus` | — | 11.13 |
| Hark | macOS desktop session or manual session cookie across platforms | — | `hark` | — | 11.13 |
| OpenDesign | Current workspace’s session cookie for five-hour and weekly allowances | — | `opendesign` | — | 11.13 |
| Third-party APIs | New API, Sub2API or compatible account preset, New API key, or custom balance URL | — | `thirdparty` | — | 11.12 |

## Platform checks

- Resolve the user and app-data roots for the host platform, including the reference’s documented overrides. CatPaw is opt-in in the reference and its desktop memory database discovery covers macOS and Windows. MiMo Desktop and WorkBuddy’s local app quota have macOS and Windows paths. Manual or managed browser methods have their own coverage. [CatPaw](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/catpaw.md) · [MiMo](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/mimo.md) · [WorkBuddy](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/providers/workbuddy.md)
- In 11.14, check WSL separately on Windows. Reference discovery is opt-in and uses running distributions. The WSL usage marker set covers 41 of the 45 catalog IDs. Cursor, CatPaw, Reasonix and Cherry Studio have no WSL marker there. SQLite collection can require a headless agent in the distribution. The WSL session-detail fallback lists Claude Code, CodeBuddy, Codex, DeepSeek Harness, Oh My Pi, Pi, OmO Native and WorkBuddy. [WSL registration](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/clientSourceRegistration.js) · [WSL session detail](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/sessionDetailResolver.js)
- Rust has WSL2 fixture results for Codex and Claude files, mirrored-session deduplication, and a closed Hermes SQLite export. Other WSL sources, session details after a distribution stops, and a restart observed after the live replay remain open. [WSL results](WINDOWS_WSL_USAGE.md)

## Acceptance evidence

- For usage, check discovery, totals and date boundaries with representative local inputs. Replay an update, repeat a scan and remove or archive a source where supported. Check overlap between formats or host and WSL files before counting both.
- For session details, check the session list, title, grouped turns and token values from the documented inputs. Record narrower support such as titles without local turn data in its own row evidence.
- For limits, check the supported sign-in method, account separation, refresh and reset, empty allowance, and offline and authorization failures. Record which checks use fixtures, which use the reference adapter, and which use a real account.
- For 11.15, link each row to its implementation and test evidence. Keep untested host, credential and data combinations open in the checklist until verified.

Run the matrix check with Python 3 and a local checkout of the reference tag. It compares every row and capability against the published matrix, then checks the usage and limits IDs against their source catalogs. [Verification script](../scripts/check_provider_coverage.py)

```powershell
python scripts/check_provider_coverage.py "../Token Monitor Desktop/token-monitor"
```
