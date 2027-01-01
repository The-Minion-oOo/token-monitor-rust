# Yearly recap

[All features](../README.md#dashboard) · **Where:** Dashboard window → Recap · **Systems:** Windows, macOS, Linux

## Summary

The Recap tells a year of your usage as a short animation, and ends with a card you can save or copy. Nothing is read or worked out before you open it. Everything is made on your computer and nothing is uploaded.

## Details

### Chapters

A chapter appears only when there is enough to tell.

| Chapter | Appears when |
| --- | --- |
| Opening, the year, summary | Always |
| Active time | At least one hour of active time |
| Tools | Two or more tools, or one tool over at least seven days |
| Models | Two or more models |
| Clock | At least 20 sessions with a known start time |
| Busiest day | At least seven days, and the peak is 1.3 times the typical day |
| Projects | Two or more named projects |
| What the AI wrote | Most tokens have a known input and output split |
| Subscriptions | They returned at least what they cost, and most usage has a price |

### Controls

- **Begin** or **Autoplay** plays the story. You can pause it, or choose a chapter from the line at the bottom.
- Left and right arrows, or Page Up and Page Down, move between steps. Space plays and pauses.
- In the clock chapter you can guess the busiest hour before you select **Reveal**.
- Bottom left, choose a year or the last 365 days. **Hide names** replaces names of projects, sessions and devices with letters.

The last 365 days is offered once your usage reaches back into last year. In January the page opens on the year that just ended, if it has at least seven active days.

### Several devices

The header's device picker applies here. Another device's session times and projects appear only when it shares session details and project names with your [Hub](shared-data.md), and it only shares this month's. The page says so. The subscriptions chapter needs all devices selected, because subscriptions aren't kept by device.

### The card and the video

| Setting | Choices | Default |
| --- | --- | --- |
| Shape | 4:5, 1:1, 16:9 | 4:5 |
| Theme | Dark, Light | Follows what you pick on the page |
| Show cost | On, Off | On |

**Save image** writes a PNG to the place you choose. **Copy image** puts it on the clipboard. The card shows figures such as active days, streak, top tool and top model, not project names or session titles.

**Save video** records the story with the card's shape and theme. Windows and macOS make an MP4. Linux uses GStreamer, which makes an MP4 when H.264 plugins are installed and a WebM otherwise. Without GStreamer the app says so. The **Cancel** button stops a recording.

### The invitation

From 15 December to 31 January, if the year has at least seven active days, the app asks once whether to play the recap. **Later** leaves a card at the top of Home, which you can dismiss. The tray menu also gets a recap item in that season. Opening the Recap ends the offer for that year.

### What is saved

`recap.json` in the app's data folder remembers which offer you saw, and two records that can't be split by year later: the most sessions at once and the longest run. Without that note, a later year leaves those two out.

## How it works

```mermaid
flowchart LR
  A["Scanner report<br/>daily history and sessions"] --> B["Desk::gather"]
  H["Device histories<br/>from the Hub"] --> B
  B --> C["Snapshot::new<br/>figures and chapters"]
  C --> D["Story and Stage<br/>particles"]
  D --> E["Card PNG"]
  D --> F["Video encoder"]
```

1. Opening the tab makes the app collect the report (`recap_frame` in `windows.rs`).
2. `recap::data::Desk::gather` puts this computer and the chosen devices together.
3. `crate::recap::Snapshot::new` computes every figure once and decides which chapters exist.
4. `recap::page::Page` draws the story. If the particle renderer can't start, a flat 2D view takes over.
5. `card.rs` composes the image, and `video.rs` draws frames off screen into an encoder.

### Code preview

From [`src/windows/recap/invite.rs`](../../src/windows/recap/invite.rs):

```rust
pub(in crate::windows) fn season(today: NaiveDate) -> Option<i32> {
    match (today.month(), today.day()) {
        (12, 15..) => Some(today.year()),
        (1, _) => Some(today.year() - 1),
        _ => None,
    }
}
```

This decides when the recap is offered, and for which year.

From [`src/recap.rs`](../../src/recap.rs):

```rust
        // Subscriptions return something by calendar year.
        let value = range.year().and_then(options.values).filter(|value| {
            value.multiple >= 1.0 && value.paid > 0.0 && priced(&days) >= tokens * 0.8
        });
```

The subscription chapter is shown only for a calendar year that paid off and is mostly priced.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/recap.rs`](../../src/recap.rs) | Every figure and the chapter rules | `Snapshot` |
| [`src/recap/formations.rs`](../../src/recap/formations.rs) | Particle shapes | `form` |
| [`src/windows/recap/data.rs`](../../src/windows/recap/data.rs) | Gathers devices and subscriptions | `gather` |
| [`src/windows/recap/page.rs`](../../src/windows/recap/page.rs) | Playback and keys | `Page` |
| [`src/windows/recap/card.rs`](../../src/windows/recap/card.rs) | Card layout and saving | `Ratio` |
| [`src/windows/recap/video.rs`](../../src/windows/recap/video.rs) | Video export | `record` |
| [`src/windows/recap/invite.rs`](../../src/windows/recap/invite.rs) | Season offer and year notes | `Invite` |

## Limits

- Titles of another device's sessions are not shown.
- The two lifetime records can be missing for past years.
- With system animations off, scenes stand still.

## More

Related: [Dashboard](dashboard.md), [Activity](activity.md), [Subscriptions](subscriptions.md), [Devices](devices.md), [Tray](tray.md), [History](history.md)

Test results: [WINDOWS_RECAP.md](../WINDOWS_RECAP.md)
