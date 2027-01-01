# Connect to a Hub

[All features](../README.md#phone-and-other-computers) · **Where:** Settings → Multi-device Sync → Sync method → Connect to a hub · **Systems:** Windows, macOS, Linux

## Summary

Connect this computer to a Hub running elsewhere to see all your devices together. The Hub can be this app on another computer, the standalone Hub, or the original Token Monitor Hub. Nothing is sent before you press **Save** on a new Hub, and sharing this computer's usage is switched on in that form unless you turn it off.

## Details

### Adding a Hub

| Field | What to enter |
| --- | --- |
| Hub name | Any name, such as Home |
| Hub URL | The address of the Hub |
| Second URL (optional) | Its other address, for home and away |
| Secret | The Hub's secret |

`http://` is accepted only for private, loopback and Tailscale addresses. Anywhere else needs `https://`. A second address works only when both start with `http://`.

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Share local usage with this Hub | On, off | On in the new Hub form |
| Sync upload frequency | Live, every 10, 20 or 30 minutes | Live |
| Download Hub history for all-device views and exports | On, off | Off |
| Additional sync | Spend, history, sessions, details, projects, titles | All off |

[Shared data](shared-data.md) explains each one.

### Several Hubs

You can save more than one Hub and switch between them with the menu at the top. **Add Hub…** is the last entry. Only the chosen Hub is connected. Each keeps its own sharing choices. **Remove Hub** appears when more than one is saved.

### Two addresses

With a home address and a Tailscale address, the computer stays connected at home and away. The home address must prove it is your Hub before the secret is sent there, and the same goes for the second address. The status line says which network is in use.

### Status messages

| Message | Meaning |
| --- | --- |
| Connected | Live updates are coming in |
| Can't reach the hub: Wrong or missing secret | The secret was refused |
| Connection refused: hub not running or wrong port | Nothing listens there |
| Connection timed out | A firewall or the network blocks it |
| Host not found | Check the address |
| The Hub could not prove who it is | Check the secret, or use only one URL |

After a refused secret the app no longer reconnects on its own at startup. A lost connection is retried with growing pauses up to 15 seconds.

### Devices and removal

The page lists the devices the Hub knows. A device that has gone stale can be removed from the Hub there.

### What is saved

Saved Hubs and their choices are in the app's profile folder, with each secret encrypted by the system.

## How it works

```mermaid
flowchart LR
  A["Saved Hub"] --> B["Endpoint checks the address"]
  B --> C["find proves which address is yours"]
  C --> D["Live stream"]
  D --> E["Views of all devices"]
  F["Local scan"] --> G["Offer built by outgoing.rs"]
  G --> H["Sender uploads"]
  H --> I["Hub"]
  I --> D
```

1. `Receiver` in `src/windows/hub_receiver.rs` owns the saved Hubs in `profiles.rs` and starts a connection.
2. `Endpoint` in `src/hub_endpoint.rs` refuses unsafe addresses.
3. `Connection::start` in `src/hub_client.rs` reads `/api/stats/stream` and reconnects when it drops.
4. With two addresses, `find` in `src/hub_client/find.rs` asks both for a proof and picks one.
5. `Known::offer` in `src/windows/outgoing.rs` builds what may leave, and `src/hub_client/sender.rs` uploads it to `/api/ingest`.

Private Hubs are reached without a proxy. Public HTTPS Hubs follow the [network proxy](network-proxy.md) setting.

### Code preview

From [`src/hub_client/find.rs`](../../src/hub_client/find.rs):

```rust
pub(super) async fn find(client: &Client, endpoint: &Endpoint) -> Option<Failure> {
    let [first, second] = endpoint.both()?;
    let [first, second] =
        [(first, endpoint.trusts_first()), (second, false)].map(async |(address, trusted)| {
            match probe(client, endpoint, address).await {
                Ok(proven) if proven || trusted => Ok(()),
                Ok(_) => Err(Failure::Unproven),
                Err(failure) => Err(failure),
            }
        });
```

This decides that an address which cannot prove itself is not used, unless it is the one trusted first.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/hub_receiver.rs`](../../src/windows/hub_receiver.rs) | Saved Hubs, connect, select, remove | `Receiver` |
| [`src/hub_client.rs`](../../src/hub_client.rs) | Connection and live stream | `Connection` |
| [`src/hub_client/find.rs`](../../src/hub_client/find.rs) | Picks between two addresses | `find` |
| [`src/hub_endpoint.rs`](../../src/hub_endpoint.rs) | Which addresses are allowed | `Endpoint` |

## Limits

- One Hub is connected at a time.
- Changing a Hub's address or secret resets its Additional sync choices.
- A secret shorter than 16 characters works but is flagged as guessable.
- A single `http://` address is not encrypted and is not asked for a proof.

## More

- [Host a Hub](host-a-hub.md)
- [Shared data](shared-data.md)
- [Devices](devices.md)
- [Saved Hubs notes](../WINDOWS_SAVED_HUBS.md)
- [Hub client notes](../WINDOWS_DESKTOP_HUB_CLIENT.md)
