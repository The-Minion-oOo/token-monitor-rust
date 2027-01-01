# Tools and Models

[All features](../README.md#main-window) · **Where:** the Tools and Models views of the main window · **Systems:** Windows, macOS, Linux

## Summary

The Tools view splits the selected date range by tool, and the Models view splits it by model, each with tokens and an estimated cost. Both count this computer and the other devices of a connected Hub. A cost is an estimate from price lists, and tokens without a price are left out of it.

## Details

### Tools view

Each tool that has usage in the range gets a bar, its tokens and its cost. Select a row to open it. An open row shows either its token parts (input with and without cache hit, output) or its models with their shares, chosen with the **Tokens** and **Models** switch below the list.

- Tools are listed by tokens unless you pinned or dragged them in the tool list.
- Usage the total counts but no tool claims appears as its own unclassified row.
- The two versions of Qoder can share one row. **Show versions separately** splits them.
- With no usage in the range, the view shows placeholders and the reason.

### Models view

Models are ranked by tokens, or by cost if **Model ranking** is set to **Cost** and at least one price is known. **Filter models** beside the total searches the names. A custom name set for a model is used here, and models with the same custom name are added together. Selecting a row opens its token parts.

### Tool list (Settings → Collection)

The list of tools has two separate switches. **Track** controls whether the app collects that tool. **Show** controls whether it appears in the Tools view. Hiding a tool does not remove it from the total.

| Control | What it does |
| --- | --- |
| Pin | Puts the tool at the top |
| Drag, or arrow keys | Changes the order |
| Reset order | Drops pins and order, back to most tokens first |
| Search tools | Finds a tool by name |
| Open a row | Source folders, how it is read, Today, This Month and All Time, **Re-scan this tool** and **Show in file manager** |

At least one tool stays tracked. Tools that weren't found are folded into a group of their own.

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Track (per tool) | On, off | All tools tracked |
| Show in the Tools list (per tool) | Shown, hidden | Shown |
| Model ranking | Tokens, Cost | Tokens |
| Show versions separately (Qoder) | On, off | Off for a new profile, on for an older one |

**Model ranking** is in **Settings → Main**, in the Models row of the view list.

### What is saved

The order, pins and hidden tools are kept in `tool-list.json`, and the ranking choice in `model-ranking.json`, in the app's data folder. Neither view sends anything. Custom names and prices are covered in [Model pricing](model-pricing.md).

## How it works

```mermaid
flowchart LR
  A["Local scan and history"] --> C["UsageView for the period"]
  B["Other Hub devices"] --> C
  C --> D["Tools view<br/>tools_usage.rs"]
  C --> E["Models view<br/>models_view.rs"]
  F["tool-list.json"] --> D
  G["Model names and ranking"] --> D
  G --> E
```

1. `TrayApp::tools_usage_ui` takes the usage for the period and adds the other devices.
2. `tool_list::Settings::listed` drops hidden and unused tools and sorts the rest.
3. The rows are drawn by `usage_rows`. An open tool shows `categories` or `show_models`.
4. For models, `ranked` combines the models of all tools, adds an unattributed row for any tokens left over, and sorts.

### Code preview

From [`src/windows/tool_list.rs`](../../src/windows/tool_list.rs):

```rust
    pub(super) fn listed(&self, totals: ByTool<u128>) -> Vec<Tool> {
        let saved = &self.saved.value;
        let mut tools: Vec<_> = Tool::ALL
            .into_iter()
            .filter(|&tool| totals[tool.index()] != 0 && !saved.hides(tool))
            .collect();
        tools.sort_by_key(|&tool| (saved.place(tool), Reverse(totals[tool.index()])));
        tools
    }
```

A tool needs usage and must not be hidden; my own order comes first and tokens break the tie.

From [`src/windows/models_view.rs`](../../src/windows/models_view.rs):

```rust
    let by_cost = settings.ranks_by_cost() && models.values().any(|row| row.cost_usd > 0.0);
```

Ranking by cost only takes effect when there is a cost to rank by.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/tools_usage.rs`](../../src/windows/tools_usage.rs) | Tools view | `tools_usage_ui` |
| [`src/windows/models_view.rs`](../../src/windows/models_view.rs) | Models view, search and ranking | `ranked` |
| [`src/windows/tool_list.rs`](../../src/windows/tool_list.rs) | Order, pins, hidden and tracked tools | `Settings` |
| [`src/windows/tool_details.rs`](../../src/windows/tool_details.rs) | What an open row of the tool list shows | `Details` |
| [`src/windows/usage_rows.rs`](../../src/windows/usage_rows.rs) | Shared row, bars and token parts | `categories` |

## Limits

- A model breakdown exists only where the logs for those days can still be read.
- Unpriced tokens are counted but have no cost. The info mark beside a cost says how many.
- Hiding a tool changes the list only, not the totals.

## More

[Home](home.md) · [Model pricing](model-pricing.md) · [Collection](collection.md) · [History](history.md) · Test results: [All Time by model](../WINDOWS_MODEL_USAGE.md), [Today and This Month by model](../WINDOWS_PERIOD_MODELS.md)
