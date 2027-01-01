# ChatGPT tasks (Codex Work)

[All features](../README.md#what-gets-counted) · **Where:** Settings → Collection → Codex Work · **Systems:** Windows, macOS, Linux

## Summary

ChatGPT can run tasks of its Chat and Work tabs on this computer, and Codex keeps no log of them. The app can count them from what OpenAI's server reports while they run. Both collection switches are experimental and off by default.

## Details

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Collect local Codex Work usage | On, off | Off |
| Collect Codex cloud usage | On, off | Off |
| Show local Codex Work and cloud task usage | On, off | On |

The card appears only while Codex is tracked. Codex has to be signed in with ChatGPT. Turning **Show** off leaves recorded tasks out of the totals without deleting them.

### Which tasks count

- **Local tasks:** only when the server says they run in the environment of a `codex exec-server` process on this computer.
- **Cloud tasks:** only the ones you started in ChatGPT's app on this computer. The app finds them in `.codex-global-state.sqlite` in the Codex folder, which it only reads. A cloud task keeps its cloud folder name as its project.

### What leaves the computer

While a task can run here, the app connects to `codex-cloud-backend.chatgpt.com` with the sign-in in Codex's `auth.json`, through the app's proxy settings. It lists tasks, subscribes to the ones that count and reads their names, models, folders, states and token counts. It sends no prompts, files, approvals or usage, and it never starts a turn. The sign-in is only read, never renewed or saved again.

### Timing and errors

Tasks are listed every five seconds while one runs and every 30 seconds otherwise. If the server refuses the sign-in, nothing more is sent until `auth.json` changes. After other errors the wait doubles each time, up to ten minutes.

### What can be missing

The first reading after each connection only sets the starting point, because the server can repeat an old one. A task with a single reading, or one that ran while the app was closed, is not counted and cannot be recovered.

### What is saved

Each task becomes a small log in `usage/codex-work` in the app's data folder, with token counts, model, folder and name. The scanner reads it like a Codex session. Once Codex writes its own log for the same task, only that log counts, also for days already saved.

## How it works

```mermaid
sequenceDiagram
    participant App as Observer
    participant Server as codex-cloud-backend
    participant Disk as codex-work logs
    participant Scan as Scanner
    App->>App: find codex exec-server and auth.json
    App->>Server: connect with the Codex sign-in
    App->>Server: thread/list
    App->>Server: thread/resume for running tasks
    Server-->>App: token usage updates
    App->>Disk: write a session log
    Scan->>Disk: read it like a Codex session
```

1. `Observer::start` runs only when Codex is tracked and a collection switch is on.
2. `Access::read` reads the sign-in and finds what can count: environments from `executors::environments` and cloud tasks from ChatGPT's saved state.
3. `Session` talks to the server and `own_task` keeps only tasks that belong to this computer.
4. The ledger in `codex_work.rs` turns readings into session logs.
5. `leave_out_logged` drops a recorded task when Codex has its own log of it.

### Code preview

From [`src/usage/codex_work/observer.rs`](../../src/usage/codex_work/observer.rs):

```rust
const SERVER: &str = "https://codex-cloud-backend.chatgpt.com/";
/// How often tasks are listed while one runs. The server tells when another one starts.
const POLL: Duration = wait(5);
/// How often tasks are listed while none runs, and how often this computer is checked for
/// something that can run one. The server tells when something that ran one is gone.
const IDLE: Duration = wait(30);
/// The longest wait after failures in a row.
const LONGEST: Duration = wait(600);
```

This names the one server it talks to and how often.

From [`src/usage/codex_work.rs`](../../src/usage/codex_work.rs):

```rust
impl Default for Choice {
    fn default() -> Self {
        Self {
            collect: false,
            cloud: false,
            show: true,
        }
    }
}
```

Nothing is collected until you turn a switch on, and what was recorded counts by default.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/usage/codex_work.rs`](../../src/usage/codex_work.rs) | Logs, counting and duplicates | `leave_out_logged` |
| [`src/usage/codex_work/observer.rs`](../../src/usage/codex_work/observer.rs) | Connection and which tasks count | `Observer` |
| [`src/usage/codex_work/executors.rs`](../../src/usage/codex_work/executors.rs) | Finds task runners on this computer | `environments` |
| [`src/usage/codex_work/socket.rs`](../../src/usage/codex_work/socket.rs) | The web socket | `connect` |

## Limits

- Experimental. Short tasks can be missed.
- Accounts marked as government accounts are not observed, because they use another server.
- The app has to be running while a task runs.

## More

[Usage collection](collection.md), [Codex accounts](codex-accounts.md), [Network proxy](network-proxy.md). Test results: [collection](../WINDOWS_COLLECTION.md).
