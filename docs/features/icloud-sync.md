# iCloud Drive sync

[All features](../README.md#phone-and-other-computers) · **Where:** Settings → Multi-device Sync → iCloud Drive · **Systems:** macOS

## Summary

Macs can share usage totals, and optionally one subscription list, through a folder in iCloud Drive, with no Hub. It is off until you choose a folder and turn it on.

## Details

### Setting it up

1. Choose **Choose Folder…** and pick a folder in iCloud Drive.
2. Turn on **Sync usage between Macs**.
3. Do the same on each Mac with the same folder.

Choosing a different folder turns both switches off again. Only the default app profile offers this card.

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Folder in iCloud Drive | A folder | None |
| Sync usage between Macs | On, off | Off |
| Sync subscriptions between Macs | On, off | Off |

### What is shared

| Data | Contents |
| --- | --- |
| Usage | Tokens, estimated cost and unpriced tokens for Today, This Month and All Time |
| Subscriptions (only if switched on) | Plans, prices, dates, notes and account names, which every Mac with the folder can read and change |

Limits, daily history and devices are not shared this way. Turning sync off leaves what was last shared in the folder.

### What you see

**All Macs** with the count, then Today, This Month and All Time totals. Status lines say when the app is waiting for the folder, showing the last received totals, or in sync.

A Mac whose clock is more than five minutes ahead is not counted, and a warning asks you to check the date and time.

### Old and copied profiles

A Mac you no longer use keeps its last all-time total until you delete its file. If a profile is copied to another Mac, the copy gets a new device ID. To notice this, the app stores a hash of the Mac's hardware ID. The hardware ID itself is not saved or shared.

## How it works

```mermaid
flowchart LR
  A["Local reports"] --> B["Usage totals"]
  B --> C["Write own device file"]
  C --> D["iCloud Drive folder"]
  D --> E["Read the other Macs' files"]
  E --> F["All Macs totals"]
  G["Subscription list"] --> D
```

1. `Sync` in `src/windows/mac/companions/icloud.rs` holds the choices and a background worker.
2. `Store::sync` in `icloud/store.rs` reads every `device-….json` file and writes this Mac's own, at most once a minute, and at least every five minutes while nothing changes.
3. Files live in `Token Monitor Rust/sync-v1/` inside the chosen folder. Subscriptions go in `subscriptions/`.
4. Each Mac writes only its own file. For subscriptions the newest document counts, and conflicts are put aside for you to decide (`src/icloud_subscriptions.rs`).
5. A Mac that has not updated for ten minutes after its file disappears stops counting.

The settings are kept locally in `icloud-sync.json`.

### Code preview

From [`src/windows/mac/companions/icloud.rs`](../../src/windows/mac/companions/icloud.rs):

```rust
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct Consent {
    folder: Option<Folder>,
    enabled: bool,
    /// Asked for on its own, because sync first shared only usage.
    subscriptions: bool,
}
```

This shows that usage and subscriptions are two separate permissions, both off by default.

From [`src/icloud_device.rs`](../../src/icloud_device.rs):

```rust
    pub(crate) fn claim(saved: Option<Self>, machine: Option<&[u8; 16]>) -> (Self, Claim) {
        let Some(mut device) = saved else {
            return (Self::new(machine), Claim::New);
        };
        let Some(machine) = machine else {
            return (device, Claim::Unchanged);
        };
        let own = tag(device.id, machine);
        match &device.machine {
            Some(tag) if *tag == own => (device, Claim::Unchanged),
            Some(_) => {
                let mut new = Self::new(Some(machine));
                new.replaced = device.replaced;
                new.replaced.push(Replaced {
                    id: device.id,
                    revision: device.revision,
                    seen: false,
                });
                (new, Claim::New)
            }
```

This gives a profile copied to another Mac a new ID and remembers the old one.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/mac/companions/icloud.rs`](../../src/windows/mac/companions/icloud.rs) | Settings card, consent and worker | `Sync` |
| [`src/windows/mac/companions/icloud/store.rs`](../../src/windows/mac/companions/icloud/store.rs) | Reading and writing the folder | `Store` |
| [`src/icloud_device.rs`](../../src/icloud_device.rs) | This Mac's ID | `Device` |
| [`src/icloud_subscriptions.rs`](../../src/icloud_subscriptions.rs) | The shared subscription list | `Document` |

## Limits

- I have not run the writes on a real Mac, and delivery between two Macs is untested.
- Only totals and subscriptions are shared. The original Token Monitor also shares limits, history and devices through iCloud.
- My files use their own folder, so the two apps do not read each other's.
- While a file is only online, the app asks iCloud Drive to download it and shows the last totals.

## More

- [Subscriptions](subscriptions.md)
- [Shared data](shared-data.md)
- [Desktop guide](../DESKTOP_GUIDE.md)
- [Desktop parity](../DESKTOP_PARITY.md)
