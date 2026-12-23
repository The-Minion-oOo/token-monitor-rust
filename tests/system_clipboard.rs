//! Checks that the desktop UI is built with the system clipboard.
#![cfg(any(windows, target_os = "macos"))]

use egui_winit::clipboard::Clipboard;

#[test]
#[ignore = "replaces the system clipboard"]
fn copied_text_reaches_other_programs() {
    // Without the clipboard feature, each instance only sees its own text.
    let text = "Token Monitor clipboard check".to_owned();
    unsafe { Clipboard::new(None) }.set_text(text.clone());
    assert_eq!(unsafe { Clipboard::new(None) }.get(), Some(text));
}
