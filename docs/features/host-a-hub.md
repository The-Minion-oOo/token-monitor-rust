# Host a Hub on this computer

[All features](../README.md#phone-and-other-computers) · **Where:** Settings → Multi-device Sync → Sync method → Host hub on this device · **Systems:** Windows, macOS, Linux

## Summary

A Hub is a small server that collects usage from several devices and shows it back to them. This app can be that Hub, so a phone or another computer connects to your own machine and no outside service is involved. It is off by default: the sync method starts as **Local only**.

## Details

### Turning it on

Only one sync method runs at a time: **Local only**, **Connect to a hub** or **Host hub on this device**. Switching keeps saved Hubs and secrets. A new Hub first listens on this computer only, so nothing else can reach it yet.

To let a phone in, open **Pair phone** and choose **Allow my phone to connect**. That opens the Hub on your home network and Tailscale. Devices there still need the secret. See [Pair a phone](pair-a-phone.md).

Quitting the app stops the Hub for every connected device.

### Settings

| Setting | Choices | Default |
| --- | --- | --- |
| Sync method | Local only, Connect to a hub, Host hub on this device | Local only |
| Address (under Advanced) | Home network and Tailscale, or one of this computer's addresses | This computer only |
| Port | A number | 17324 |
| HTTPS reverse proxy | An `https://` address, or blank | Blank |
| Allow devices to sync session titles | On, off | Off |
| Spend from balances | On, off | Off |
| Lifetime usage history | On, off | Off |
| Session usage | On, off | Off |
| Session details (needs Session usage) | On, off | Off |
| Project names (needs Session usage) | On, off | Off |

The last five are what this computer adds to its own Hub. Totals and limits are always there. [Shared data](shared-data.md) lists each one.

### Secret

Every device needs the Hub secret. The app makes a random one of 26 characters and saves it encrypted by the system. The **Hub secret** row shows or copies it. **Regenerate** makes a new one, which disconnects paired devices until they are paired again.

After five wrong secrets the Hub answers each further wrong one more slowly, and refuses with "too many" once several are waiting. A correct secret never waits.

### Addresses

The Hub only listens on private, loopback and Tailscale addresses, never on a public one. When you move to another network (the router is different), it stays closed until you choose **Use this network**.

For access from the internet, put your own HTTPS reverse proxy in front of it. With an HTTPS address saved, the Hub listens on this computer only and the proxy forwards to its port. A plain `http://` connection on a home network is not encrypted.

### What is saved

The settings are in `android-sync.json` in the app's profile folder. Titles you allowed, shared settings and the subscription list are kept in the same profile.

## How it works

```mermaid
flowchart LR
  A["Settings: Host hub"] --> B["AndroidSync saves address and secret"]
  B --> C["Hub starts the listener"]
  D["This computer's scan"] --> C
  E["Other devices upload"] --> F["HTTP routes check the secret"]
  F --> C
  C --> G["Combined snapshot"]
  G --> H["Phone and computers read it"]
```

1. `AndroidSync::host` and `AndroidSync::start` in `src/windows/android_sync.rs` load the saved pairing and open the Hub.
2. `Hub::start_on` in `src/hub.rs` serves it. `src/hub/listener.rs` limits how many connections are open and how long a silent one lasts.
3. The app publishes its own usage with `Hub::publish` and its limits with `Hub::share_limits`.
4. `routes` maps each request. Every route except `/api/health` checks the secret.
5. `src/windows/hub_networks.rs` watches the networks and decides which addresses to open.

### HTTP routes

Send the secret as `Authorization: Bearer <secret>` or in the `x-token-monitor-secret` header.

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/api/health` | Public. Says this is a Hub and can prove it knows the secret. |
| POST | `/api/ingest` | Upload a device's full snapshot |
| POST | `/api/ingest/delta` | Upload only what changed |
| POST | `/api/ingest/compact` | Upload a compact snapshot |
| DELETE | `/api/devices/{device}` | Remove a device |
| GET | `/api/stats`, `/api/devices`, `/api/history` | Read the combined snapshot |
| GET | `/api/stats/stream` | Live updates as server-sent events, at most 32 listeners |
| GET | `/api/sync/content` | What this Hub accepts |
| PUT | `/api/sync/titles/{device}` | A device turns its session titles on or off |
| GET, PUT | `/api/sync/settings/{kind}` | Shared aliases, prices and account labels |
| GET, PUT | `/api/fixed-ranges` | Pages for completed date ranges |
| GET, PUT | `/api/all-time-projects` | Pages of all-time projects |
| GET | `/api/subscriptions` | Read the shared subscription list |
| PUT | `/api/subscriptions` | Refused: an old client format |
| PUT | `/api/v2/subscriptions` | Change the shared subscription list |
| GET, PUT | `/api/system` | System monitor readings |

Any other path answers "unauthorized" without the secret and "not found" with it.

### Code preview

From [`src/windows/android_sync.rs`](../../src/windows/android_sync.rs):

```rust
    fn bind(&self) -> SocketAddrV4 {
        let this_pc = self.networks || !self.https.is_empty();
        let ip = if this_pc {
            Ipv4Addr::LOCALHOST
        } else {
            *self.address.ip()
        };
        SocketAddrV4::new(ip, self.address.port())
    }
```

This decides that a Hub behind a proxy, or one still following networks, binds to this computer first.

From [`src/hub.rs`](../../src/hub.rs):

```rust
fn authorized(headers: &HeaderMap, secret: &[u8]) -> bool {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let Some(value) = values.next() else {
        // Token Monitor takes the secret in a header of its own too.
        let mut own = headers.get_all("x-token-monitor-secret").iter();
        let given = own.next().filter(|_| own.next().is_none());
        return given.is_some_and(|given| given.as_bytes().ct_eq(secret).into());
    };
    let value = value.to_str().ok();
    if values.next().is_some() {
        return false;
    }
    value
        .and_then(|value| value.split_once(' '))
        .is_some_and(|(scheme, token)| {
            scheme.eq_ignore_ascii_case("bearer") && bool::from(token.as_bytes().ct_eq(secret))
        })
}
```

This accepts exactly one secret, from either header, and compares it in constant time.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/hub.rs`](../../src/hub.rs) | The Hub server and its routes | `routes` |
| [`src/hub/listener.rs`](../../src/hub/listener.rs) | Connection limits and timeouts | `Bounded` |
| [`src/windows/android_sync.rs`](../../src/windows/android_sync.rs) | Saved Hub settings and their controls | `AndroidSync` |
| [`src/windows/hub_networks.rs`](../../src/windows/hub_networks.rs) | Home and Tailscale addresses | `Network` |
| [`src/windows/own_hub.rs`](../../src/windows/own_hub.rs) | Sends this computer's sessions to its own Hub | `OwnHub` |

## Limits

- IPv4 only.
- The HTTPS reverse proxy is not run by the app. I have not tested it with a particular proxy product.
- Windows may ask to allow incoming connections the first time.
- The Hub runs only while the app does. For an always-on server use the [standalone Hub](standalone-hub.md).

## More

- [Pair a phone](pair-a-phone.md)
- [Connect to a Hub](connect-to-a-hub.md)
- [Shared data](shared-data.md)
- [Standalone Hub](standalone-hub.md)
- [Android Hub notes](../ANDROID_HUB.md)
