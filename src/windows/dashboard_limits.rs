pub(super) mod claude_source;

use super::limit_providers::{CLAUDE, CODEX};
use serde::{Deserialize, Serialize};

/// The provider an older Dashboard put first. The provider list has the full order now.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Provider {
    Claude,
    Codex,
}

impl Provider {
    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Claude => CLAUDE,
            Self::Codex => CODEX,
        }
    }
}
