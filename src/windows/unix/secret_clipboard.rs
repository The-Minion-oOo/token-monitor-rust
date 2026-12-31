//! Copies a secret and asks clipboard managers to leave it out of their history.

#[cfg(target_os = "macos")]
use arboard::SetExtApple as _;
#[cfg(target_os = "linux")]
use arboard::SetExtLinux as _;
use eframe::egui::Context;
use std::convert::Infallible;

pub fn copy(ctx: &Context, secret: &str) -> Result<(), Infallible> {
    let marked = arboard::Clipboard::new()
        .and_then(|mut clipboard| clipboard.set().exclude_from_history().text(secret));
    // Some Wayland desktops only take text from the window itself.
    if marked.is_err() {
        ctx.copy_text(secret.to_owned());
    }
    Ok(())
}
