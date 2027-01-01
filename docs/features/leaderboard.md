# Leaderboard

[All features](../README.md#main-window) · **Where:** the Leaderboard view, turned on in Settings → Main · **Systems:** Windows, macOS, Linux

## Summary

The Leaderboard view shows Token Monitor's community ranking, to look at only. It is off until you turn its view on, asks the service only while it is on screen, and sends nothing about your usage.

## Details

### Turning it on

Open **Settings → Main**, pick **Leaderboard** in the view list and turn on **Show in view switcher**. The note there says whom it asks: `leaderboard.javis-ai.com`, with pictures from GitHub.

### The page

| Control | What it does |
| --- | --- |
| Period tabs | Today, this week, this month or all time |
| Everyone, Near you, Following | Whose places the list shows |
| Sort button | Ranks by tokens or by cost |
| Find a person | Searches by GitHub name |
| Trends | Replays how the ranks of the listed people moved; only for month and all time |
| A person row | Opens that person's page with their place, usage and a link to GitHub |
| Follow | Keeps the person in **Following** |
| This is me / Not me | Marks which account is yours, for **My rank** and **Near you** |

The default is Month, Everyone, by tokens. These choices are not saved between starts. Your followed people (up to 200) and your own account are.

The separate Dashboard window has a wider layout of the same page.

### What is sent and saved

Requests contain only what is asked: the period, the sort, account numbers for people you follow or marked as you, and your search text. Nothing about this computer's usage is included. As with any web request, the service and GitHub see your network address. The requests use the network proxy if one is set. `leaderboard.json` holds your followed list and your own account number and never leaves this computer.

### When something goes wrong

If the service can't be reached the page says so and offers to retry; an answer already on screen stays. An empty list explains why, for example **People you follow appear here**. A hidden account is shown as not on the leaderboard.

## How it works

```mermaid
flowchart LR
  A["Leaderboard view on screen"] --> B["Client::want"]
  B --> C["leaderboard.javis-ai.com"]
  B --> D["avatars.githubusercontent.com"]
  C --> E["Cached answers"]
  D --> E
  E --> F["Ranking, person page, replay"]
```

1. The page asks for what it draws through `Client::want` with an `Ask` value.
2. `Ask::place` builds the address for each question.
3. Answers are kept: one counts as new for a minute, and an open page asks again every five minutes.
4. A list is read in blocks of 50 people as you scroll.

### Code preview

From [`src/windows/leaderboard/service.rs`](../../src/windows/leaderboard/service.rs):

```rust
pub(super) const HOST: &str = "leaderboard.javis-ai.com";
const PICTURES: &str = "avatars.githubusercontent.com";
/// The people of one answer.
pub(super) const BLOCK: usize = 50;
```

The page only talks to these two hosts.

From [`src/windows/leaderboard.rs`](../../src/windows/leaderboard.rs):

```rust
struct Saved {
    /// The GitHub account that somebody said is theirs.
    me: Option<u64>,
    following: Vec<u64>,
}
```

These two things are all that stays between starts.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/leaderboard.rs`](../../src/windows/leaderboard.rs) | Page, tabs, list and saved choices | `Leaderboard` |
| [`src/windows/leaderboard/service.rs`](../../src/windows/leaderboard/service.rs) | Requests and caching | `Client` |
| [`src/windows/leaderboard/person.rs`](../../src/windows/leaderboard/person.rs) | A person's page | `person_ui` |
| [`src/windows/leaderboard/replay.rs`](../../src/windows/leaderboard/replay.rs) | Rank trends replay | `replay_button` |
| [`src/windows/leaderboard/wide.rs`](../../src/windows/leaderboard/wide.rs) | Layout in the Dashboard window | `dashboard_ui` |

## Limits

- You can't join or publish your own usage from this app.
- The service belongs to the original Token Monitor project, so what it shows can change.

## More

[Main window](main-window.md) · [Dashboard](dashboard.md) · [Network proxy](network-proxy.md) · Guide: [Desktop guide](../DESKTOP_GUIDE.md)
