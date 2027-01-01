# Pair a phone

[All features](../README.md#phone-and-other-computers) · **Where:** Settings → Multi-device Sync → Host hub on this device → Pair phone · **Systems:** Windows, macOS, Linux

## Summary

The phone app reads this computer's Hub, so you first [host a Hub](host-a-hub.md). Pairing shows a QR code, or the same values to type. The code contains the Hub secret, so treat it like a password.

## Details

### Steps

1. Host a Hub on this computer.
2. Open **Pair phone**. If the phone can't reach the Hub yet, choose **Allow my phone to connect**.
3. Press **Show code**. It stays hidden until then, and hides again after two minutes.
4. In the Android app open Settings → Connection → Add Hub, and scan the code.

Scanning needs Android app v0.118.0 r1 or newer.

### Tabs

| Tab | What it shows |
| --- | --- |
| QR code | The code, and a line saying where it works |
| Manual entry | Home Wi-Fi address, Tailscale address or public address, and the Hub secret |

The refresh button looks for networks again.

### Where a code works

| What the code holds | What it means |
| --- | --- |
| A public `https://` address | Works from anywhere. Anyone who photographs it can read your usage until you change the secret. |
| A home and a Tailscale address | One scan for home and away |
| Only a home address | Works on your home network |
| Only a Tailscale address | The phone needs Tailscale too |

If the saved HTTPS address is not a public name, no code is shown. The app shows the address and secret instead, because a phone can't use that name but another computer can.

If you type a home address in the phone app by hand, put it in the first field and turn on "Use Wi-Fi as the main Hub address".

### After pairing

The page shows **Phone connected** with the network it came in on, or when it was last seen. **Pair another phone** opens the code again. The app keeps only the time a phone was last seen in its settings. Which phone it was stays in memory.

### A new address

Home networks sometimes give the computer a new address. The Android app can find the Hub again (since v0.118.0 r1): it asks a candidate address to prove it knows the secret before it sends the secret. Through a proxy or port forward that proof does not match, so the phone asks you instead.

## How it works

```mermaid
sequenceDiagram
  participant P as "Pair phone page"
  participant A as "Android app"
  participant H as "Hub"
  P->>A: "QR code with address and secret"
  A->>H: "GET /api/health with a random challenge"
  H-->>A: "Identity proof"
  A->>H: "Requests with the secret"
  H-->>P: "Phone connected"
```

The proof step is what the Android app does when it looks for the Hub at a new address.

1. `PairPhone` in `src/windows/pair_phone.rs` picks the addresses and builds the text with `payload`.
2. The payload is `{"type":"token-monitor-hub","version":1,"url":…,"homeUrl":…,"secret":…}`. `homeUrl` is left out when there is none.
3. `src/hub/identity.rs` answers a challenge. The proof is an HMAC over the challenge and the address that was called, keyed with the secret.
4. `src/hub/phones.rs` recognizes the phone by its user agent on a successful request.

### Code preview

From [`src/windows/pair_phone.rs`](../../src/windows/pair_phone.rs):

```rust
    let home = home
        .as_ref()
        .map_or(["", ""], |home| [r#","homeUrl":"#, home.as_str()]);
    let mut text = Zeroizing::new(String::with_capacity(4096));
    text.push_str(r#"{"type":"token-monitor-hub","version":1,"url":"#);
    let secret = [r#","secret":"#, secret.as_str(), "}"];
    for part in [main.as_str()].into_iter().chain(home).chain(secret) {
```

This decides the field order of the code and drops `homeUrl` when there is no second address.

From [`src/hub/identity.rs`](../../src/hub/identity.rs):

```rust
pub(super) fn prove(secret: &[u8], uri: &Uri, called: Option<SocketAddr>) -> Option<Value> {
    let mut fields = uri.query()?.split('&');
    let challenge = fields.find_map(|field| field.strip_prefix("challenge="))?;
    let proper = challenge.len() == CHALLENGE
        && challenge
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    if !proper || secret.len() < STRONG {
        return None;
    }
    let proof = hmac::sign(&key(secret), signed(challenge, called?).as_bytes());
    Some(json!({"version": 1, "proof": URL_SAFE_NO_PAD.encode(proof)}))
}
```

This refuses to prove anything for a badly formed challenge or a short secret.

### Code map

| File | What it does | Start at |
| --- | --- | --- |
| [`src/windows/pair_phone.rs`](../../src/windows/pair_phone.rs) | The page, the code and the manual values | `PairPhone` |
| [`src/hub/identity.rs`](../../src/hub/identity.rs) | Proves the Hub knows the secret | `prove` |
| [`src/hub/phones.rs`](../../src/hub/phones.rs) | Notices a connected phone | `Phone` |
| [`src/windows/android_sync.rs`](../../src/windows/android_sync.rs) | Opens the Hub to the network | `AndroidSync` |

## Limits

- The proof needs a secret of at least 26 characters. The one the app makes is that long.
- The proof does not encrypt anything. Plain `http://` on a network can be read by others on it.
- Anyone who sees the code can use it until the secret is regenerated.
- The phone app is a separate project.

## More

- [Host a Hub](host-a-hub.md)
- [Shared data](shared-data.md): what the phone can read
- [Android Hub notes](../ANDROID_HUB.md)
