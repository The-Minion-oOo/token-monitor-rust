//! Copies a secret. Linux clipboards have no agreed way to keep it out of their history.

use eframe::egui::Context;
use std::convert::Infallible;

pub fn copy(ctx: &Context, secret: &str) -> Result<(), Infallible> {
    ctx.copy_text(secret.to_owned());
    Ok(())
}
