//! The limits of the AI tools on this computer. The small console build for Linux has none of
//! the code that reads them.

use chrono::{DateTime, Utc};

/// One window of a tool with a percentage.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    /// Whose color it has.
    pub(crate) vendor: &'static str,
    pub(crate) name: &'static str,
    pub(crate) window: String,
    pub(crate) left: f64,
    pub(crate) reset: Option<DateTime<Utc>>,
}

/// What setup offers: the tools in use here. Without the code there is no question.
pub(super) fn offered() -> Option<Vec<&'static str>> {
    #[cfg(desktop)]
    return Some(crate::windows::agent_limits::found());
    #[cfg(not(desktop))]
    None
}

#[cfg(desktop)]
pub(super) use crate::windows::agent_limits::{AgentLimits as Limits, choices, parse};

#[cfg(not(desktop))]
pub(super) use none::{Limits, choices, parse};

#[cfg(not(desktop))]
mod none {
    use super::Row;
    use crate::language::Language;
    use serde_json::Value;
    use std::io;
    use std::path::Path;
    use std::time::Duration;

    pub(in crate::agent) enum Limits {}

    pub(in crate::agent) fn choices() -> Vec<&'static str> {
        Vec::new()
    }

    pub(in crate::agent) fn parse(list: &str) -> Option<Vec<&'static str>> {
        list.is_empty().then(Vec::new)
    }

    impl Limits {
        pub(in crate::agent) fn open(
            _: &Path,
            _: &[&'static str],
            _: &str,
            _: Duration,
        ) -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub(in crate::agent) fn poll(&mut self) {
            match *self {}
        }

        pub(in crate::agent) fn waits(&self) -> bool {
            match *self {}
        }

        pub(in crate::agent) fn upload(&self, _: bool) -> Option<Value> {
            match *self {}
        }

        pub(in crate::agent) fn rows(&self, _: Language) -> Vec<Row> {
            match *self {}
        }
    }
}
