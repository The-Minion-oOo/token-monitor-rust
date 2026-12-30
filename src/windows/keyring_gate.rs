//! Waits for the keyring of this computer without holding up the window. On Windows, which has
//! no such thing, nothing ever waits.

use crate::secrets;
use eframe::egui::Context;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;

#[derive(Default)]
pub(super) struct Gate(Option<Receiver<()>>);

impl Gate {
    /// Whether secrets can be opened and saved without a question.
    pub(super) fn is_open() -> bool {
        secrets::is_open()
    }

    /// Whether the keyring has given its key or refused it. Until then a thread of its own asks,
    /// and the window draws again with the answer. `create` makes a key for something new, which
    /// a person has just asked for.
    pub(super) fn answered(&mut self, ctx: &Context, create: bool) -> bool {
        if Self::is_open() {
            self.0 = None;
            return true;
        }
        let Some(answer) = &self.0 else {
            if create {
                secrets::ask_again();
            }
            let (send, answer) = channel();
            let ctx = ctx.clone();
            let ask = thread::Builder::new().name("keyring".into());
            let asked = ask.spawn(move || {
                let _ = secrets::unlock(create);
                let _ = send.send(());
                ctx.request_repaint();
            });
            self.0 = asked.is_ok().then_some(answer);
            return self.0.is_none();
        };
        let waits = matches!(answer.try_recv(), Err(TryRecvError::Empty));
        if !waits {
            self.0 = None;
        }
        !waits
    }
}
