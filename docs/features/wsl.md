# Usage inside WSL

[All features](../README.md#what-gets-counted) · **Where:** Settings → Collection → WSL · **Systems:** Windows

## Summary

The app can also count tools that run inside WSL (Linux on Windows). It is off by default. It only reads distributions that are already running, and it does not wake stopped ones on purpose.

## Details

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Scan tools inside WSL | On, off | Off |

Leave it off if a headless agent inside WSL already sends the same tools, so nothing counts twice. Scanning may raise WSL's memory use.

### What is read

The app looks in `/root` and in each folder under `/home` of every running distribution. Docker's internal distributions are skipped. Log folders are read where they are. Databases and a few folders that only work inside a home are first copied to a staging folder in the app's cache, and the copy is scanned. The original database is only read.

Copies are checked every five minutes, when the running distributions change, and on **Refresh**. One home can hold up to 1 GiB of copies, with up to 65,536 files and folders for each tool. The copies can contain conversation text, because a database is copied whole. They are removed on a normal exit or when the distribution stops, and leftovers after a crash are removed at the next start.

### Detection panel

Under the switch, **WSL detection** shows Disabled, Not installed, WSL not running, No data detected or Detecting. Stopped distributions are listed by name. Each tool found shows **has data** or **no data**. The panel says **Scanning…** until the first copies exist and looks again every minute while it is open.

### Messages on Home

| Message | Meaning |
| --- | --- |
| WSL didn't answer, so totals may be low. | The distribution list took too long |
| Too large to copy from WSL, so not counted | A tool did not fit the copy limit |
| Could not copy every file from WSL, so totals may be low | A file was busy, unreadable or had a name Windows cannot hold |
| Could not read some WSL usage, so totals may be low. | The scanner could not read a copy |

When a distribution stops, live totals drop to what is still readable. Usage saved until then still counts, see [History](history.md).

## How it works

```mermaid
flowchart LR
    List["wsl.exe<br/>running distributions"] --> Homes["Linux homes"]
    Homes --> Direct["Log folders<br/>read in place"]
    Homes --> Copy["Database copies<br/>in wsl-staging"]
    Direct --> Scan["Scanner run with<br/>Windows files"]
    Copy --> Scan
    Scan --> Merge["Merged report"]
    Merge --> Views["Totals and views"]
```

1. `wsl::Sources` asks for the running distributions and looks for homes, with a five second limit on the listing.
2. `FILE_ROOTS` lists the folders read in place, and `COPIED_ROOTS` the ones scanned from a copy.
3. `wsl/snapshots.rs` copies a database with its write-ahead log and checks that it did not change in between.
4. `wsl/merge.rs` and `wsl/reports.rs` join the reports of the homes with the Windows report.
5. If a scan takes too long, homes are scanned one at a time for an hour so a slow one cannot hold back the rest.

### Code preview

From [`src/usage/wsl.rs`](../../src/usage/wsl.rs):

```rust
const DISCOVERY_TTL: Duration = Duration::from_secs(30);
/// How often databases are copied again. Javis reads WSL at the same interval.
const COPY_INTERVAL: Duration = Duration::from_secs(300);
/// How long homes are scanned on their own after one of them held up all usage.
const APART: Duration = Duration::from_secs(3600);
```

These are the timers for finding distributions, copying databases and isolating a slow home.

From [`src/usage/wsl/snapshots.rs`](../../src/usage/wsl/snapshots.rs):

```rust
pub(super) const LIMITS: Limits = Limits {
    bytes: 1024 * 1024 * 1024,
    entries: 65_536,
};
```

This is the size limit of the copies for one home.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/usage/wsl.rs`](../../src/usage/wsl.rs) | Discovery, roots, messages | `Sources` |
| [`src/usage/wsl/detection.rs`](../../src/usage/wsl/detection.rs) | What the panel shows | `detect` |
| [`src/usage/wsl/snapshots.rs`](../../src/usage/wsl/snapshots.rs) | Safe copies of databases | `Limits` |
| [`src/usage/wsl/merge.rs`](../../src/usage/wsl/merge.rs) | Joining reports | `merge` |
| [`src/windows/wsl_panel.rs`](../../src/windows/wsl_panel.rs) | The detection rows | `Panel` |

## Limits

- Two homes with the same session, for example a cloned distribution, both count.
- Cursor, CatPaw, Reasonix and Cherry Studio are not looked for inside WSL.
- Live databases in a real WSL2 distribution have had limited testing. The checks mostly use generated folders.
- Active time comes from the main scan only, so a copied source adds tokens and cost.

## More

[Usage collection](collection.md), [History](history.md), [Headless agent](headless-agent.md). Test results: [WSL usage](../WINDOWS_WSL_USAGE.md).
