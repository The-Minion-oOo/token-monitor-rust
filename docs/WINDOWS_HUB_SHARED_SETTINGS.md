# Shared settings from a Windows Hub

Open **Settings → Multi-device Sync**, connect to a Hub, and open **Additional sync → Shared settings**. Choose **Model aliases**, **Custom pricing**, or **Account labels**, then choose **Read from Hub**. Each group has its own revision.

Make the changes and choose **Save to Hub**. If another client saved a newer revision, review **Current Hub values** before saving again. You can load those values or keep your draft for comparison. Custom prices use USD per million tokens. A blank rate stays unknown, and zero is a free rate.

Use **Load Windows entries into draft** to start a shared model alias or pricing edit from Windows. Use **Copy saved Hub entries to Windows** to apply the saved entries to the local app. Other local models and tier-specific pricing stay in place.

The Hub saves shared documents with its profile. Authorized readers can request the value at `/api/sync/settings/<kind>`. The live usage stream carries the three revision numbers. Quota cards use shared labels when a successful quota check identifies an account, plan, or project. [Javis shared settings contract](https://github.com/Javis603/token-monitor/blob/v0.108.0/docs/API.md)

## Automatic model settings

In **Shared settings**, choose **Start with Windows values** or **Start with Hub values**. This decides which value wins when the same model already has an alias or rate on both sides. Entries unique to either side are kept. After that choice, edits and removals follow this Hub in the background, and so does the order of accounts in AI Tool Limits. Without it, that order stays on this computer. If the Hub has a value that Windows can’t use, the app tries again after 5 seconds and then waits longer each time, up to about 40 minutes. A new value on either side is tried right away. **Stop automatic sync** leaves the saved model settings on each device.

Model aliases affect the display. Choose **Off**, **Group duplicates**, or **Hide provider prefixes** in **Models and pricing**. Several model IDs can use the same display name. Custom rates still apply to the recorded model IDs.

## Codex account labels

Connect to a saved Hub and open the Codex Limits card. Use **Shared account label** to save a name or clear it. The name can be an email address of up to 64 characters, which **Mask account emails** hides like any other. The card uses the label for the verified Codex workspace, even when two workspaces use the same sign-in email.

When a saved Hub is connected, reorder verified accounts with the drag handle or the keyboard. The Hub receives their verified keys and keeps accounts that exist only on other devices. Accounts without a verified identity can still be ordered on this computer.

You can save an edit while that Hub reconnects. The app keeps the edit across a restart and sends it when the same saved Hub is available again. Other account names and provider settings stay in place. Changing a saved Hub’s address or secret gives that connection a separate set of pending edits. [Account label replay](../benchmarks/windows_hub_codex_labels.py)

## Shared labels in Tool quotas

Connect to a saved Hub, open **Settings → AI Tool Limits**, and turn on Antigravity, Grok, Hermes, Notion, OpenDesign, Volcengine Ark, Z.ai Team, Qoder, Sub2API, WorkBuddy Personal, Command Code, or Factory Droid. After a verified result, its row offers **Shared account label**. Notion labels follow the signed-in user and workspace. OpenDesign labels follow the workspace. Ark labels follow each verified plan. A Z.ai Team label follows the selected organization and project across API key rotation.

Use **Shared settings → Account labels** to order the two Ark plans. An order saved from another desktop applies to the current result without checking the provider again. Pending edits for these providers carry over across restarts and need a build that supports provider labels. [Provider label and order replay](../benchmarks/windows_hub_provider_labels.py)

I used two generated Z.ai Team projects against the Rust and Javis v0.108.0 Hubs. Both tests matched the reference project keys, applied a changed order, replayed a desktop label edit after restart, and saved an explicit clear. The other provider's labels and the saved order were preserved. The fixture uses generated quota replies. The app checks one selected Team project at a time. [Replay with `--provider zaiteam`](../benchmarks/windows_hub_provider_labels.py) · [Javis project identity](https://github.com/Javis603/token-monitor/blob/v0.108.0/src/shared/providers/zaiteam/limits.js)

### Qoder account labels

Qoder labels follow the user ID returned by the selected quota request. The global and China sites keep separate labels, and a rotated session cookie keeps the same label when the response returns the same ID. A response with no usable ID still shows its quota.

```mermaid
flowchart LR
    Global["Global personal quota"] --> GlobalLabel["Global shared label"]
    China["China team quota"] --> ChinaLabel["China shared label"]
    GlobalLabel --> Hub["Saved Hub"]
    ChinaLabel --> Hub
```

I used generated personal and team replies with 25% and 20% used. Javis v0.109.0's Qoder adapter produced the two keys from those replies. The Rust desktop applied the saved ordering, replayed a queued edit after restart, and cleared a label against both the Rust and Javis Hubs. The unrelated provider kept its original entry. The replay supplies two cards together. A regular quota check uses the selected URL. [Replay with `--provider qoder`](../benchmarks/windows_hub_provider_labels.py) · [Javis Qoder adapter](https://github.com/Javis603/token-monitor/blob/v0.109.0/src/shared/providers/qoder/limits.js)

### Sub2API account labels

A successful Sub2API balance check uses the deployment address and verified account ID to find the shared label. The same account ID on another deployment has its own label. Changing the access token keeps the label when the deployment and verified ID stay the same.

Two generated deployments returned the same account ID. Javis v0.109.0 produced distinct keys for the deployments and kept the first key after token rotation. The Rust desktop matched those keys against both Hubs. It applied the saved ordering, replayed an edit after restarting, and cleared the label without changing the other provider. Neither deployment addresses nor account IDs or access tokens appeared in the pending edit journal. [Replay with `--provider thirdparty`](../benchmarks/windows_hub_provider_labels.py) · [Javis Sub2API adapter](https://github.com/Javis603/token-monitor/blob/v0.109.0/src/shared/providers/thirdparty/limits.js)

The replay provides two generated cards together. A regular balance check reads the deployment entered in Tool quotas.

### WorkBuddy account labels

A successful WorkBuddy Personal quota check can use a shared label when a package that still counts confirms the account ID. China and International keep separate labels even when their quota replies carry the same ID. A new access token keeps the label for the same verified account. A reading can still display credits when there is no confirmed label.

I used the same generated response in both regions and rotated the access tokens. Javis v0.109.0 returned a different key for each region and kept both keys after rotation. The Rust desktop matched the keys against the Rust and Javis Hubs, applied a changed order, replayed a saved edit after restarting, and cleared the label. The pending edit file used the hashed key. Neither the fixture account ID nor the credentials appeared in that file.

The replay supplies both regions together. A regular WorkBuddy check uses the selected region. [Replay with `--provider workbuddy`](../benchmarks/windows_hub_provider_labels.py) · [Javis WorkBuddy adapter](https://github.com/Javis603/token-monitor/blob/v0.109.0/src/shared/providers/workbuddy/limits.js)

## Windows replay

I ran two Windows clients against both the Rust and Javis v0.108.0 Node Hubs. For every document, both clients could read a saved revision. A stale save returned `409` with the current value. The retry saved the next revision. Two simultaneous saves against the same revision returned one `200` and one `409`.

| Shared setting | First save | Retry after conflict | Clear | After restart |
| --- | ---: | ---: | ---: | ---: |
| Model aliases | 1 | 2 | 3 | 5 |
| Custom pricing | 1 | 2 | 3 | 5 |
| Account labels | 1 | 2 | 3 | 5 |

I checked that wrong or missing secrets received `401`, malformed values kept the current revision, and shared values stayed out of usage stats. The Windows tests also cover explicit plan-label clears, Unicode account labels after restart, and copying model entries while keeping local tier rules. [Windows replay script](../benchmarks/windows_hub_shared_settings.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_hub_shared_settings_results.json)

## Windows usage regression

I reran the 3,160-log Codex and Claude Code workload on Windows build 26300 with the Hub off. Both result files record the same Rust executable and pinned scanner. [Rust build commit](https://github.com/The-Minion-oOo/token-monitor-rust/commit/a827087beb1a82c2d8b68f40d2c6003aab04cd83)

| Measurement | Result | Samples |
| --- | ---: | --- |
| Cold usage ready | 3,474.5 ms median | 2 starts |
| Warm usage ready | 219 ms median | 2 starts |
| Live usage update | 1,963.5 ms median | 4 edits |
| Dashboard private memory | 141.3 MiB | 5-second interval |
| Hidden private memory | 142.3 MiB | 5-second interval |
| Hidden CPU | 25.7 CPU seconds per minute | 5-second interval, extrapolated |

[Raw Windows benchmark](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_hub_shared_settings_legacy_rust_results.json) · [Benchmark runner](../benchmarks/windows_baseline.py)

### Command Code account labels

A verified Command Code account can use a shared label. The label follows the account across cookie rotation and subscription changes. The quota check still shows its meters when the account lookup fails or returns no usable user ID.

I compared two generated replies with Javis v0.109.0. The Rust desktop matched the reference keys, applied the saved card order, replayed an offline edit after restarting, and cleared a label against both Hubs. The other provider's label stayed in place. The pending edit journal held the shared key and label without the input credentials or the connection address.

The replay loads two generated accounts together. A regular Windows quota check uses the selected account. Live Command Code sign-in remains open. [Replay with `--provider commandcode`](../benchmarks/windows_hub_provider_labels.py) · [Javis Command Code adapter](https://github.com/Javis603/token-monitor/blob/v0.109.0/src/shared/providers/commandcode/limits.js)

### Factory Droid account labels

Factory Droid can show a shared label when the account profile supplies a verified user ID. Rotating the bearer keeps the label for the same account. If the profile is unavailable, the selected account still shows its quota.

I used two generated profiles. The Rust desktop matched the Javis v0.109.0 account keys, followed the saved order, applied an offline edit after restart, and cleared a label against both Hubs. The other provider kept its saved label. The pending edit journal held the shared key and label. The replay loads two accounts together. [Factory label replay](../benchmarks/windows_hub_provider_labels.py) · [Javis Factory adapter](https://github.com/Javis603/token-monitor/blob/v0.109.0/src/shared/providers/factory/limits.js)
