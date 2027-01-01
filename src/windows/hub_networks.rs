//! The networks a hosted Hub can be open on: the one at home, and Tailscale.
//!
//! A router can give this computer another address. The Hub then follows, but only on the network
//! that was chosen. It knows that network by the hardware address of its router, of which it keeps
//! a hash.

use super::system;
use crate::hub;
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::net::Ipv4Addr;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Network {
    pub(super) address: Ipv4Addr,
    pub(super) tailscale: bool,
    /// Stands for the router, where the system knows it.
    pub(super) router: Option<String>,
}

impl Network {
    fn can_be_home(&self) -> bool {
        !self.tailscale && !is_tailscale(self.address)
    }
}

/// Whether an address is from the range of Tailscale. Some mobile networks use it too.
pub(super) fn is_tailscale(address: Ipv4Addr) -> bool {
    let [first, second, ..] = address.octets();
    first == 100 && (64..128).contains(&second)
}

/// The networks this computer is in now, Tailscale first.
pub(super) fn current() -> Vec<Network> {
    let routers = system::routers().unwrap_or_default();
    let tailscale = system::tailscale().unwrap_or_default();
    let mut addresses = system::addresses().unwrap_or_default();
    addresses.retain(|address| !address.is_loopback() && hub::allowed_bind(*address));
    addresses.sort_unstable_by_key(|address| (!is_tailscale(*address), *address));
    addresses.dedup();
    let network = |address| Network {
        address,
        tailscale: is_tailscale(address) && tailscale.contains(&address),
        router: routers
            .iter()
            .find(|(at, _)| *at == address)
            .map(|(_, router)| mark(router)),
    };
    addresses.into_iter().map(network).collect()
}

fn mark(router: &[u8; 6]) -> String {
    let hash = Sha256::digest([b"token-monitor-home-network".as_slice(), router].concat());
    hash.iter().take(16).fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The network to offer as the one at home. `last` comes first, then one with a router, because
/// virtual machines have networks of their own without one.
pub(super) fn offered(networks: &[Network], last: Option<Ipv4Addr>) -> Option<&Network> {
    let home = || networks.iter().filter(|network| network.can_be_home());
    home()
        .find(|network| Some(network.address) == last)
        .or_else(|| home().find(|network| network.router.is_some()))
        .or_else(|| home().next())
}

/// Where the chosen home network is now, if this computer is in it. `open` tells whether the Hub
/// is open on an address already, for a moment in which the system doesn't know the router.
pub(super) fn home(
    networks: &[Network],
    address: Ipv4Addr,
    router: &str,
    open: impl Fn(Ipv4Addr) -> bool,
) -> Option<Ipv4Addr> {
    let ours = |network: &&Network| match &network.router {
        _ if !network.can_be_home() => false,
        // Without a known router, only the chosen address itself counts.
        _ if router.is_empty() => network.address == address,
        Some(known) => known == router,
        None => network.address == address && open(address),
    };
    let mut found = networks.iter().filter(ours).map(|network| network.address);
    let first = found.next()?;
    Some(if first == address || found.any(|other| other == address) {
        address
    } else {
        first
    })
}

pub(super) fn tailscale(networks: &[Network]) -> Option<Ipv4Addr> {
    let mut found = networks.iter().filter(|network| network.tailscale);
    found.next().map(|network| network.address)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(last: u8, router: Option<&str>) -> Network {
        Network {
            address: Ipv4Addr::new(192, 168, 1, last),
            tailscale: false,
            router: router.map(str::to_owned),
        }
    }

    fn tail() -> Network {
        Network {
            address: Ipv4Addr::new(100, 101, 102, 103),
            tailscale: true,
            router: None,
        }
    }

    #[test]
    fn the_hub_follows_only_the_router_at_home() {
        let saved = Ipv4Addr::new(192, 168, 1, 20);
        let at = |networks: &[Network], router, open| home(networks, saved, router, |_| open);
        let moved = [tail(), network(31, Some("home"))];
        assert_eq!(at(&moved, "home", false), Some(moved[1].address));
        // The same address in another network, such as a café, stays closed.
        let elsewhere = [network(20, Some("café")), tail()];
        assert_eq!(at(&elsewhere, "home", true), None);
        // Two adapters in the same network keep the chosen address.
        let both = [network(9, Some("home")), network(20, Some("home"))];
        assert_eq!(at(&both, "home", false), Some(saved));
        // The system forgets the router for a moment, or doesn't know it yet.
        let unknown = [network(20, None)];
        assert_eq!(at(&unknown, "home", true), Some(saved));
        assert_eq!(at(&unknown, "home", false), None);
        // Where it never knows the router, the Hub stays with the chosen address.
        assert_eq!(at(&unknown, "", false), Some(saved));
        assert_eq!(at(&moved, "", false), None);
        assert_eq!(home(&[tail()], tail().address, "", |_| true), None);
        assert_eq!(tailscale(&moved), Some(tail().address));
        assert_eq!(tailscale(&both), None);
        // A mobile network can give out an address from the same range.
        let mobile = Network {
            tailscale: false,
            ..tail()
        };
        assert_eq!(tailscale(std::slice::from_ref(&mobile)), None);
        let only = std::slice::from_ref(&mobile);
        assert_eq!(home(only, mobile.address, "", |_| true), None);
        assert_eq!(offered(&[mobile], None), None);
    }

    #[test]
    fn a_network_with_a_router_is_offered_before_a_virtual_one() {
        let networks = [tail(), network(1, None), network(20, Some("home"))];
        assert_eq!(offered(&networks, None), Some(&networks[2]));
        let last = Some(networks[1].address);
        assert_eq!(offered(&networks, last), Some(&networks[1]));
        assert_eq!(offered(&networks[..2], None), Some(&networks[1]));
        assert_eq!(offered(&networks[..1], None), None);
    }

    #[test]
    fn the_system_tells_about_its_networks() {
        let own = system::addresses().unwrap();
        for network in current() {
            assert!(own.contains(&network.address) && hub::allowed_bind(network.address));
            assert!(network.router.is_none_or(|router| router.len() == 32));
            assert!(!network.tailscale || is_tailscale(network.address));
        }
        assert!(system::routers().is_ok());
        assert_ne!(mark(&[1; 6]), mark(&[2; 6]));
    }
}
