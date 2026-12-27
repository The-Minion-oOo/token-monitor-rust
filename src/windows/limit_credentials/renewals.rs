//! What a provider gave in place of a saved credential that had ended. It is kept beside the
//! saved ones, so a change in Settings can't bring the ended one back.

use super::*;
use crate::profile_json::DirectoryLock;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const FILE: &str = "limit-renewals.json";
const LOCK: &str = "limit-renewals.lock";
/// Longer than one renewal takes.
const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Default, Deserialize, Serialize)]
struct Renewed {
    accounts: Vec<Entry>,
}

#[derive(Deserialize, Serialize)]
struct Entry {
    id: u64,
    /// The mark of the saved credential it replaces.
    of: String,
    protected: String,
}

impl Entry {
    fn belongs(&self, record: &Record) -> bool {
        self.id == record.id && self.of == record.mark()
    }
}

fn scope(record: &Record) -> String {
    let Record {
        check, id, host, ..
    } = record;
    format!("token-monitor-rust/limit-renewal/{check}/{id}/{host}")
}

/// The renewed credentials of one profile, which several copies of the app can use at once.
#[derive(Clone)]
pub(in crate::windows) struct Renewals(PathBuf);

impl Renewals {
    pub(in crate::windows) fn new(state_root: &Path) -> Self {
        Self(state_root.to_owned())
    }

    fn read(&self) -> io::Result<Renewed> {
        match profile_json::read_limited(&self.0.join(FILE), FILE_LIMIT) {
            // Nothing can be got back from a damaged one.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                ) =>
            {
                Ok(Renewed::default())
            }
            result => result,
        }
    }

    fn write(&self, renewed: &Renewed) -> io::Result<()> {
        profile_json::write_limited(&self.0.join(FILE), renewed, FILE_LIMIT)
    }

    /// The credential of an account as it is now.
    pub(in crate::windows) fn open(&self, record: &Record) -> io::Result<Credential> {
        let saved = record.open()?;
        let renewed = self.read()?;
        let Some(entry) = renewed.accounts.iter().find(|entry| entry.belongs(record)) else {
            return Ok(saved);
        };
        match unseal::<Credential>(&scope(record), &entry.protected) {
            Err(error) if error.kind() != io::ErrorKind::InvalidData => Err(error),
            Ok(renewed)
                if tool_limits::destination(&record.check, &renewed)
                    == Some(record.host.as_str()) =>
            {
                Ok(renewed)
            }
            _ => Ok(saved),
        }
    }

    /// Waits until no other copy of the app renews anything.
    pub(in crate::windows) fn turn(&self, cancelled: &AtomicBool) -> io::Result<Turn<'_>> {
        let start = Instant::now();
        loop {
            match profile_json::lock_directory(&self.0, LOCK) {
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock
                        && start.elapsed() < PATIENCE
                        && !cancelled.load(Ordering::Relaxed) =>
                {
                    thread::sleep(Duration::from_millis(50));
                }
                lock => {
                    return Ok(Turn {
                        renewals: self,
                        _lock: lock?,
                    });
                }
            }
        }
    }

    /// Forgets what belongs to no saved account. While another copy renews one, that copy
    /// does it.
    pub(super) fn tidy(&self, saved: &[Record]) {
        let Ok(mut renewed) = self.read() else {
            return;
        };
        let lost = |entry: &Entry| !saved.iter().any(|record| entry.belongs(record));
        if renewed.accounts.iter().any(lost)
            && let Ok(_lock) = profile_json::lock_directory(&self.0, LOCK)
            && let Ok(now) = self.read()
        {
            renewed = now;
            renewed.accounts.retain(|entry| !lost(entry));
            let _ = self.write(&renewed);
        }
    }
}

/// The right to renew credentials, until it is dropped.
pub(in crate::windows) struct Turn<'a> {
    renewals: &'a Renewals,
    _lock: DirectoryLock,
}

impl Turn<'_> {
    /// Whether something can be kept. A token that counts once isn't spent before this.
    pub(in crate::windows) fn ready(&self) -> io::Result<()> {
        self.renewals.write(&self.renewals.read()?)
    }

    pub(in crate::windows) fn keep(
        &self,
        record: &Record,
        credential: &Credential,
    ) -> io::Result<()> {
        let mut renewed = self.renewals.read()?;
        renewed.accounts.retain(|entry| entry.id != record.id);
        renewed.accounts.push(Entry {
            id: record.id,
            of: record.mark(),
            protected: seal(&scope(record), credential)?,
        });
        // The account can have been removed or replaced meanwhile.
        if let Ok(saved) = load(&self.renewals.0.join(super::FILE)) {
            let known = |entry: &Entry| saved.accounts.iter().any(|record| entry.belongs(record));
            renewed.accounts.retain(known);
        }
        self.renewals.write(&renewed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: &str) -> Credential {
        Credential::new(key.into(), String::new())
    }

    fn saved(credentials: &Credentials) -> Record {
        credentials.accounts("deepseek").next().unwrap().clone()
    }

    #[test]
    fn a_renewed_credential_lasts_as_long_as_the_saved_one() {
        let root = tempfile::tempdir().unwrap();
        let mut credentials = Credentials::open(root.path());
        let id = credentials.save(None, "deepseek", &key("fixture-old"));
        let id = id.unwrap();
        let first = saved(&credentials);
        let renewals = Renewals::new(root.path());
        let never = AtomicBool::new(false);
        let opened = |record: &Record| renewals.open(record).unwrap();
        assert!(opened(&first) == key("fixture-old"));
        let turn = renewals.turn(&never).unwrap();
        turn.ready().unwrap();
        turn.keep(&first, &key("fixture-new")).unwrap();
        assert!(opened(&first) == key("fixture-new"));
        let file = root.path().join(FILE);
        assert!(!fs::read_to_string(&file).unwrap().contains("fixture"));

        // Another copy of the app waits, and gives up when its check is cancelled.
        let other = Renewals::new(root.path());
        assert!(other.turn(&AtomicBool::new(true)).is_err());
        thread::scope(|scope| {
            let waits = scope.spawn(|| other.turn(&never).map(|_| other.open(&first).unwrap()));
            thread::sleep(Duration::from_millis(80));
            turn.keep(&first, &key("fixture-newer")).unwrap();
            drop(turn);
            assert!(waits.join().unwrap().unwrap() == key("fixture-newer"));
        });

        // Renaming keeps it, and a credential that is pasted again comes first.
        credentials.rename(id, "Work").unwrap();
        assert!(opened(&saved(&credentials)) == key("fixture-newer"));
        credentials
            .save(Some(id), "deepseek", &key("fixture-pasted"))
            .unwrap();
        assert!(opened(&saved(&credentials)) == key("fixture-pasted"));
        assert!(renewals.read().unwrap().accounts.is_empty());

        // An account that was removed while it was renewed leaves nothing.
        let gone = saved(&credentials);
        let turn = renewals.turn(&never).unwrap();
        credentials.remove(id).unwrap();
        turn.keep(&gone, &key("fixture-late")).unwrap();
        assert!(renewals.read().unwrap().accounts.is_empty());
        fs::write(&file, "damaged").unwrap();
        turn.ready().unwrap();
    }
}
