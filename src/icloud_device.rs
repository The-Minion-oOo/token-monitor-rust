//! Which file in the shared iCloud folder belongs to this Mac.
//!
//! A copied profile brings its device ID to another Mac, for example with Migration Assistant.
//! Two Macs would then replace each other's file, so the ID holds only on the Mac it was made for.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Device {
    pub(crate) id: Uuid,
    pub(crate) revision: u64,
    /// Tells the Mac apart without naming it. The random ID keeps two profiles from being linked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) machine: Option<String>,
}

/// What has to happen before a claimed ID is used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Claim {
    Unchanged,
    /// The file on this Mac has to be saved.
    Save,
    /// The ID is a new one. What was saved for the old one belongs to another Mac.
    New,
}

impl Device {
    /// `machine` is the hardware ID, if macOS gave one. It is never saved.
    pub(crate) fn new(machine: Option<&[u8; 16]>) -> Self {
        let id = Uuid::new_v4();
        Self {
            id,
            revision: 0,
            machine: machine.map(|machine| tag(id, machine)),
        }
    }

    /// The device of this Mac from what the profile has.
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
            Some(_) => (Self::new(Some(machine)), Claim::New),
            // An earlier version saved it. If two Macs have it, the folder shows that.
            None => {
                device.machine = Some(own);
                (device, Claim::Save)
            }
        }
    }
}

fn tag(id: Uuid, machine: &[u8; 16]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"token-monitor-icloud-device");
    hash.update(id.as_bytes());
    hash.update(machine);
    format!("{:x}", hash.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copied_profile_gets_an_id_of_its_own() {
        let macs = [[1; 16], [2; 16]];
        let (first, claim) = Device::claim(None, Some(&macs[0]));
        assert_eq!((claim, first.revision), (Claim::New, 0));
        let used = Device {
            revision: 40,
            ..first
        };
        let again = Device::claim(Some(used.clone()), Some(&macs[0]));
        assert_eq!(again, (used.clone(), Claim::Unchanged));

        let (copy, claim) = Device::claim(Some(used.clone()), Some(&macs[1]));
        assert_eq!((claim, copy.revision), (Claim::New, 0));
        assert_ne!(copy.id, used.id);
        // Without a hardware ID the saved one stays.
        let unknown = Device::claim(Some(used.clone()), None);
        assert_eq!(unknown, (used, Claim::Unchanged));
    }

    #[test]
    fn an_id_from_an_earlier_version_stays_and_the_hardware_id_is_never_saved() {
        let id = Uuid::new_v4();
        let saved = format!(r#"{{"id":"{id}","revision":7}}"#);
        let machine = *Uuid::new_v4().as_bytes();
        let saved: Device = serde_json::from_str(&saved).unwrap();
        let (device, claim) = Device::claim(Some(saved), Some(&machine));
        assert_eq!((device.id, device.revision, claim), (id, 7, Claim::Save));

        let text = serde_json::to_string(&device).unwrap().to_lowercase();
        let machine = Uuid::from_bytes(machine);
        for plain in [machine.to_string(), machine.simple().to_string()] {
            assert!(!text.contains(&plain));
        }
        // The same Mac looks different in another profile.
        let machine = machine.into_bytes();
        assert_ne!(tag(id, &machine), tag(Uuid::new_v4(), &machine));
    }
}
