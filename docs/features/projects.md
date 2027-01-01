# Projects

[All features](../README.md#main-window) · **Where:** the Projects view of the main window · **Systems:** Windows, macOS, Linux

## Summary

Projects shows the tokens and estimated cost of each folder you worked in, across every tool. A project is named after its folder, and folders with the same name count as one project.

## Details

### The list

The dates in the title row set the range, from Today to All Time. It is the same range that Home and the other views use. Rows are sorted by tokens and show the project's name, its folder where that differs from the name, tokens, cost and a usage bar. Select a row to open it below, then use **Tools** or **Models** in the footer to change the split of the bar and the details. **Search projects** filters by name or folder. The search only filters the rows, the total above stays the same.

| Setting | Choices | Default |
| --- | --- | --- |
| Breakdown of an open project | Tools, Models | Tools |

### How usage gets a project

- The folder comes from the scanner. When it can't tell, the app reads it from the session transcript.
- A linked Git worktree counts toward its repository, also after the worktree is deleted, once the app has seen it.
- Usage with no known folder appears under **Unassigned**.
- Worktrees are only followed into folders that can be opened, for WSL only in a running distribution.

### With several devices

With a Hub, rows with the same project name from every device are added together. Other devices share their projects only if they send them. This computer sends its project names only after **Project names** is turned on under **Additional sync**, which has a separate switch for a saved Hub and for the Hub this app hosts. See [Shared data](shared-data.md). The [Dashboard](dashboard.md) lists the same work as workspaces.

### Differences from other views

Projects is built from the logs that are still readable now. Trends and All Time can keep totals after a log was deleted, so the two can differ for the same dates. The estimate under the total covers the whole period, including Unassigned, and says how many tokens have no price.

### What is saved

The chosen breakdown is kept in `project-breakdown.json`. The links from worktrees to repositories are kept in `project-roots.json` with the local history.

### When something goes wrong

While the logs are read the view says **Reading project usage…**. If a read fails after an earlier one worked, the last results stay with a note.

## How it works

```mermaid
flowchart LR
  A["Tokscale report<br/>grouped by session and folder"] --> B["project_roots<br/>which project a folder is"]
  B --> C["read_projects"]
  C --> D["ProjectReport"]
  E["Shared rows of other devices"] --> F["joined_projects"]
  D --> F
  F --> G["ProjectView list"]
```

1. The collector asks the scanner for usage grouped by session and workspace.
2. `ProjectRoots` in `src/usage/project_roots.rs` gives each folder one spelling, follows a worktree to its repository and remembers that link.
3. `read_projects` in `src/usage.rs` groups rows by the folder's name in lower case.
4. `ProjectView::join` in `src/windows.rs` adds what other devices share.
5. The list is drawn by `project_rows`, with the split chosen in `project_shares`.

### Code preview

From [`src/usage.rs`](../../src/usage.rs):

```rust
        // Folders with one name are one project, as in the lists of several devices.
        let name = folder.map(|folder| crate::hub::projects::shared_key(&folder.label));
        let project = projects.entry(name.clone()).or_insert_with(|| {
            let name = folder.map_or("Unassigned", |folder| &folder.label);
            Project::new(folder.map(|folder| folder.path.clone()), name.to_owned())
        });
```

The folder's name, not its full path, decides which rows belong together.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/projects.rs`](../../src/projects.rs) | The project row, its totals and search | `Project` |
| [`src/usage/project_roots.rs`](../../src/usage/project_roots.rs) | Folder spelling, worktrees and remembered links | `ProjectRoots` |
| [`src/usage.rs`](../../src/usage.rs) | Builds the report from scanner rows | `read_projects` |
| [`src/windows.rs`](../../src/windows.rs) | State and list of the Projects view | `ProjectView` |
| [`src/windows/project_rows.rs`](../../src/windows/project_rows.rs) | Rows, bars and the open row | `show` |
| [`src/windows/project_shares.rs`](../../src/windows/project_shares.rs) | Tools or Models split | `Preference` |

## Limits

- Two unrelated folders with the same name are shown as one project.
- Without a scanner folder or a readable transcript, usage stays Unassigned.
- A worktree removed before the app ever saw it can't be traced to its repository.
- Reasonix sessions aren't counted as sessions of a project.

## More

[Sessions](sessions.md) · [Dashboard](dashboard.md) · [Shared data](shared-data.md) · [Devices](devices.md) · Test results: [Dashboard and projects](../WINDOWS_DASHBOARD.md), [Projects from a Hub](../WINDOWS_HUB_PROJECTS.md)
