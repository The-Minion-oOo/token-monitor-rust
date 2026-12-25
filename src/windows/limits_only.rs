//! The parts of the Windows app that read limits. macOS and Linux build only these until they
//! share the rest.

pub(crate) mod agent_limits;
pub(crate) mod codex_limits;
mod currency;
mod http;
mod hub_receiver {
    mod account_sync;
    pub(super) use account_sync::{Identity as AccountIdentity, Provider as AccountProvider};
}
pub(crate) mod limit_checks;
pub(crate) mod limit_credentials;
mod limit_history;
pub(crate) mod limit_providers;
pub(crate) mod limit_readings;
pub(crate) mod limit_settings;
pub(crate) mod proxy;
mod shared_limits;
pub(crate) mod tool_limits;

use crate::profile_json;
