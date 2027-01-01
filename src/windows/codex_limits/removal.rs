//! Removes an account that was added here: Codex signs out of it and its folder is deleted.
//! No other folder is touched.

use super::accounts::{Choice, Profiles};
use super::login::{FAILED, SIGNED_IN, wait};
use super::rpc;
use crate::desktop_locale::{fill, phrase};
use crate::platform::in_background;
use crate::windows::private_folder::{self, Place};
use crate::windows::proxy;
use eframe::egui::{self, Context, Ui};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const TIME_LIMIT: Duration = Duration::from_secs(30);
/// A check of the account that was stopped can hold a file for a moment.
const TRIES: usize = 20;
const STAYED: &str = "Could not delete the folder of the Codex account. Try again.";
const IN_USE: &str = "Codex uses this account now. Switch to another one first.";
const FOREIGN: &str = "This folder wasn’t made by Token Monitor, so it stays.";

#[derive(Default)]
pub(super) struct Removals {
    /// The page asks about this one.
    asks: Option<Choice>,
    /// The answer was yes.
    pub(super) confirmed: Option<Choice>,
    running: Option<Removal>,
}

struct Removal {
    choice: Choice,
    /// Whether Codex signed out, or why the folder is still there.
    ended: Receiver<Result<bool, &'static str>>,
    cancelled: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for Removal {
    fn drop(&mut self) {
        // Only the sign-out is cut short. The folder is deleted all the same.
        self.cancelled.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run(
    exe: Option<&Path>,
    root: &Path,
    home: &Path,
    route: Option<&proxy::Route>,
    cancelled: &AtomicBool,
) -> Result<bool, &'static str> {
    // Before Codex starts too, because behind a link it would sign out of another folder.
    let ours = || match private_folder::place(root, SIGNED_IN, home) {
        Place::Ours if private_folder::marked(home) => Ok(true),
        Place::Gone => Ok(false),
        _ => Err(FOREIGN),
    };
    if !ours()? {
        return Ok(true);
    }
    let signed_out = logout(exe, home, route, cancelled)?;
    for _ in 0..TRIES {
        if !ours()? || private_folder::remove_owned(home).is_ok() {
            return Ok(signed_out);
        }
    }
    Err(STAYED)
}

pub(super) fn logout(
    exe: Option<&Path>,
    home: &Path,
    route: Option<&proxy::Route>,
    cancelled: &AtomicBool,
) -> Result<bool, &'static str> {
    let _home = private_folder::hold(home).map_err(|_| FOREIGN)?;
    if !private_folder::marked(home) {
        return Err(FOREIGN);
    }
    private_folder::verify_account_files(home).map_err(|_| FOREIGN)?;
    Ok(exe.is_some_and(|exe| {
        let mut command = Command::new(exe);
        rpc::in_managed_home(&mut command, home)
            .arg("logout")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(route) = route {
            route.apply(&mut command);
        }
        let child = in_background(&mut command).spawn();
        child.is_ok_and(|mut child| wait(&mut child, TIME_LIMIT, cancelled, FAILED).is_ok())
    }))
}

impl Profiles {
    pub(super) fn removing(&self) -> bool {
        self.removals.running.is_some()
    }

    /// Removes the account that was confirmed, with `exe`, which is the installed Codex.
    pub(super) fn remove(
        &mut self,
        choice: Choice,
        executable: impl FnOnce() -> Option<PathBuf> + Send + 'static,
        route: Option<proxy::Route>,
        ctx: &Context,
    ) {
        if self.removing() || self.signing_in() || self.switching() || choice == self.active() {
            return;
        }
        // Signing out of its older copy could sign Codex out too.
        if self.current() == Some(self.slot(choice)) {
            self.message = Some(IN_USE);
            return;
        }
        let (Some(home), Some(normal)) = (
            self.managed_home(choice).map(Path::to_owned),
            self.home(Choice::Default).map(Path::to_owned),
        ) else {
            self.message = Some(FOREIGN);
            return;
        };
        // Nothing reads it from here on, also when its folder can't be deleted.
        self.message = self.set_beside(choice, false).err();
        if self.message.is_some() {
            return;
        }
        let root = self.login_root();
        let (send, ended) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let (stop, ctx) = (Arc::clone(&cancelled), ctx.clone());
        let worker = thread::Builder::new()
            .name("codex-logout".into())
            .spawn(move || {
                let same = normal.canonicalize().ok().zip(home.canonicalize().ok());
                let result = if same.is_some_and(|(normal, home)| normal == home) {
                    Err(FOREIGN)
                } else {
                    run(executable().as_deref(), &root, &home, route.as_ref(), &stop)
                };
                let _ = send.send(result);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            });
        match worker {
            Ok(worker) => {
                self.removals.running = Some(Removal {
                    choice,
                    ended,
                    cancelled,
                    worker: Some(worker),
                });
            }
            Err(_) => self.message = Some(STAYED),
        }
    }

    /// Takes the end of a removal. Returns whether an account went.
    pub(super) fn poll_removal(&mut self) -> bool {
        let Some(removal) = &self.removals.running else {
            return false;
        };
        let ended = match removal.ended.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return false,
            ended => ended.unwrap_or(Err(STAYED)),
        };
        let choice = removal.choice;
        self.removals.running = None;
        let removed = ended.and_then(|signed_out| {
            self.forget(choice)?;
            Ok(if signed_out {
                "Removed the Codex account."
            } else {
                "Removed the Codex account from this computer. Codex could not sign out, so OpenAI may keep the session until it expires."
            })
        });
        self.message = Some(removed.unwrap_or_else(|message| message));
        removed.is_ok()
    }

    /// The button of an account that was added here, and its question.
    pub(super) fn removal_ui(&mut self, ui: &mut Ui, choice: Choice) {
        let added = self.managed_home(choice);
        if !added.is_some_and(|home| private_folder::is_named(home, SIGNED_IN)) {
            return;
        }
        let profile = self.shown(ui, choice);
        if self.removals.asks != Some(choice) {
            let label = fill(ui, "Remove {profile}", &[("profile", &profile)]);
            if ui.button(label).clicked() {
                self.removals.asks = Some(choice);
            }
            return;
        }
        ui.label(fill(
            ui,
            "Remove {profile}? Codex signs out of it, and its folder in this app is deleted. Your own Codex sign-in stays as it is.",
            &[("profile", &profile)],
        ));
        ui.horizontal(|ui| {
            let confirm = egui::RichText::new(phrase(ui, "Confirm remove"));
            let confirm = confirm.color(ui.visuals().error_fg_color);
            if ui.button(confirm).clicked() {
                self.removals.asks = None;
                self.removals.confirmed = Some(choice);
            }
            if ui.button(phrase(ui, "Cancel")).clicked() {
                self.removals.asks = None;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_look::rows::clicked;
    use crate::platform::testing::{link_folder, stand_in};
    use crate::windows::codex_limits::accounts::Profile;
    use std::fs;
    use std::time::Instant;

    const NUMBER: &str = "0123456789ABCDEF";

    struct Fixture {
        root: tempfile::TempDir,
        profiles: Profiles,
    }

    impl Fixture {
        /// The user's own Codex folder, one that was added here and one that was prepared.
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let own = root.path().join(".codex");
            let mut test = Self {
                profiles: Profiles::open(root.path().join("profiles.json"), own.clone()),
                root,
            };
            let added = test.added();
            let prepared = test.root.path().join(format!("work/account-{NUMBER}"));
            for (label, home) in [("Own", own), ("Added", added), ("Prepared", prepared)] {
                fs::create_dir_all(&home).unwrap();
                fs::write(home.join("auth.json"), "fixture").unwrap();
                if label == "Added" {
                    private_folder::mark_owned(&home).unwrap();
                    test.profiles
                        .add(Profile::managed(label.into(), home))
                        .unwrap();
                } else if label != "Own" {
                    test.profiles.add(Profile::new(label.into(), home)).unwrap();
                }
            }
            test
        }

        fn added(&self) -> PathBuf {
            // The command that makes a link takes only backslashes.
            let root = self.root.path().join("codex-accounts");
            root.join(format!("account-{NUMBER}"))
        }

        fn signed_in(&self, folder: &str) -> bool {
            self.root.path().join(folder).join("auth.json").is_file()
        }

        /// Removes it with a stand-in for Codex. Returns whether it went and how Codex was run.
        fn remove(&mut self, choice: Choice, does: &str) -> (bool, Option<String>) {
            let exe = self.root.path().join("codex.cmd");
            let ran = self.root.path().join("ran.txt");
            let _ = fs::remove_file(&ran);
            // The exit is all it does besides, and both systems write it the same way.
            let batch = format!("echo %* %CODEX_HOME%>\"%~dp0ran.txt\"\r\n{does}");
            let shell = does.replace("/b ", "");
            let shell = format!("echo \"$* $CODEX_HOME\" > \"$here/ran.txt\"\n{shell}");
            stand_in(&exe, &batch, &shell);
            self.profiles
                .remove(choice, move || Some(exe), None, &Context::default());
            let started = Instant::now();
            let mut removed = false;
            while self.profiles.removing() {
                assert!(started.elapsed() < Duration::from_secs(20));
                removed |= self.profiles.poll_removal();
                thread::sleep(Duration::from_millis(5));
            }
            (removed, fs::read_to_string(ran).ok())
        }

        fn slots(&self) -> Vec<(u64, &str)> {
            let beside = self.profiles.beside().into_iter();
            let slots = beside.map(|own| own.slot());
            slots
                .map(|slot| (slot, self.profiles.name(slot).unwrap()))
                .collect()
        }
    }

    #[test]
    fn an_added_account_goes_with_its_sign_in_and_no_other() {
        let mut test = Fixture::new();
        assert_eq!(test.slots(), [(2, "Added"), (3, "Prepared")]);
        let (removed, ran) = test.remove(Choice::Saved(0), "");
        assert!(removed);
        assert_eq!(test.profiles.message, Some("Removed the Codex account."));
        let home = test.added();
        assert!(ran.unwrap().trim().ends_with(&format!("account-{NUMBER}")));
        assert!(!home.exists());
        assert!(test.signed_in(".codex") && test.signed_in(&format!("work/account-{NUMBER}")));
        // The other one keeps its number, and the next one gets a new one, also after a restart.
        assert_eq!(test.slots(), [(3, "Prepared")]);
        let path = test.root.path().join("profiles.json");
        test.profiles = Profiles::open(path, test.root.path().join(".codex"));
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("auth.json"), "fixture").unwrap();
        private_folder::mark_owned(&home).unwrap();
        let next = Profile::managed("Next".into(), home.clone());
        test.profiles.add(next).unwrap();
        assert_eq!(test.slots(), [(3, "Prepared"), (4, "Next")]);

        // A sign-out that fails doesn't keep the sign-in here, and the page says so.
        let (removed, ran) = test.remove(Choice::Saved(1), "exit /b 1");
        assert!(removed && ran.unwrap().contains(" logout "));
        assert!(!home.exists());
        let message = test.profiles.message.unwrap();
        assert!(message.contains("Codex could not sign out"));

        // Neither does a Codex that was uninstalled, nor a folder that is gone already.
        fs::create_dir_all(&home).unwrap();
        private_folder::mark_owned(&home).unwrap();
        assert_eq!(
            run(
                None,
                &test.profiles.login_root(),
                &home,
                None,
                &AtomicBool::new(false)
            ),
            Ok(false)
        );
        assert!(!home.exists());
        assert_eq!(
            run(
                None,
                &test.profiles.login_root(),
                &home,
                None,
                &AtomicBool::new(false)
            ),
            Ok(true)
        );
    }

    #[test]
    fn a_link_and_a_folder_from_elsewhere_stay_and_codex_is_not_started() {
        let mut test = Fixture::new();
        let (removed, ran) = test.remove(Choice::Saved(1), "");
        assert_eq!((removed, ran), (false, None));
        assert!(test.profiles.message.unwrap().contains("so it stays"));
        assert!(test.signed_in(&format!("work/account-{NUMBER}")));

        // A link to the user's own folder in place of the added one.
        let (home, own) = (test.added(), test.root.path().join(".codex"));
        fs::remove_dir_all(&home).unwrap();
        link_folder(&own, &home);
        assert!(home.join("auth.json").is_file());
        let (removed, ran) = test.remove(Choice::Saved(0), "");
        assert_eq!((removed, ran), (false, None));
        assert!(test.signed_in(".codex") && home.join("auth.json").is_file());
        // It isn't read any more.
        assert_eq!(test.slots(), [(3, "Prepared")]);

        // The default profile and the active one have no removal.
        assert_eq!(test.remove(Choice::Default, ""), (false, None));
        assert!(test.signed_in(".codex"));
    }

    #[test]
    fn a_managed_root_that_became_a_link_is_left_alone() {
        let mut test = Fixture::new();
        let root = test.profiles.login_root();
        let moved = test.root.path().join("moved-accounts");
        fs::rename(&root, &moved).unwrap();
        link_folder(&moved, &root);
        assert_eq!(test.remove(Choice::Saved(0), ""), (false, None));
        assert!(moved.join(format!("account-{NUMBER}/auth.json")).is_file());
    }

    #[test]
    fn linked_credentials_and_manually_registered_homes_are_left_alone() {
        let mut test = Fixture::new();
        let own = test.root.path().join(".codex/auth.json");
        let linked = test.added().join("auth.json");
        fs::remove_file(&linked).unwrap();
        fs::hard_link(&own, &linked).unwrap();
        assert_eq!(test.remove(Choice::Saved(0), ""), (false, None));
        assert!(own.is_file() && linked.is_file());

        let prepared = test.profiles.login_root().join("account-0000000000000002");
        fs::create_dir(&prepared).unwrap();
        private_folder::mark_owned(&prepared).unwrap();
        test.profiles
            .add(Profile::new("Manual".into(), prepared.clone()))
            .unwrap();
        assert_eq!(test.remove(Choice::Saved(2), ""), (false, None));
        assert!(prepared.is_dir());
    }

    #[test]
    fn the_page_asks_before_it_removes_an_added_account() {
        let mut test = Fixture::new();
        let mut click = |name: &str| {
            clicked(Some(name), |ui| {
                for choice in [Choice::Default, Choice::Saved(0)] {
                    test.profiles.removal_ui(ui, choice);
                }
            });
            (
                test.profiles.removals.asks,
                test.profiles.removals.confirmed,
            )
        };
        let own = Some(Choice::Saved(0));
        assert_eq!(click("Remove Added"), (own, None));
        assert_eq!(click("Cancel"), (None, None));
        assert_eq!(click("Remove Added"), (own, None));
        assert_eq!(click("Confirm remove"), (None, own));
        assert!(test.added().is_dir());
    }
}
