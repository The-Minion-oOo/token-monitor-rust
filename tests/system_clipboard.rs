//! Checks that the desktop UI is built with the system clipboard.
#![cfg(any(windows, target_os = "macos"))]

use egui_winit::clipboard::Clipboard;
use std::sync::{Mutex, PoisonError};

#[cfg(windows)]
#[path = "../src/windows/secret_clipboard.rs"]
mod secret_clipboard;

/// The tests share one system clipboard.
static SYSTEM: Mutex<()> = Mutex::new(());

#[test]
#[ignore = "replaces the system clipboard"]
fn copied_text_reaches_other_programs() {
    let _turn = SYSTEM.lock().unwrap_or_else(PoisonError::into_inner);
    // Without the clipboard feature, each instance only sees its own text.
    let text = "Token Monitor clipboard check".to_owned();
    unsafe { Clipboard::new(None) }.set_text(text.clone());
    assert_eq!(unsafe { Clipboard::new(None) }.get(), Some(text));
}

#[cfg(windows)]
#[test]
#[ignore = "replaces the system clipboard"]
fn a_copied_secret_stays_out_of_the_clipboard_history() {
    use std::{ptr, slice};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    let _turn = SYSTEM.lock().unwrap_or_else(PoisonError::into_inner);
    let secret = "generated-clipboard-secret";
    secret_clipboard::copy(&Default::default(), secret).unwrap();
    let text = unsafe { Clipboard::new(None) }.get();
    assert_eq!(text.as_deref(), Some(secret));

    for name in ["CanIncludeInClipboardHistory", "CanUploadToCloudClipboard"] {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // The clipboard owns the data, which stays valid until it is closed.
        let value = unsafe {
            assert_ne!(OpenClipboard(ptr::null_mut()), 0);
            let data = GetClipboardData(RegisterClipboardFormatW(wide.as_ptr()));
            let value = (!data.is_null()).then(|| {
                let bytes = GlobalLock(data).cast::<u8>();
                let value = slice::from_raw_parts(bytes, GlobalSize(data)).to_vec();
                GlobalUnlock(data);
                value
            });
            CloseClipboard();
            value
        };
        assert_eq!(value.as_deref(), Some(&[0; 4][..]), "{name}");
    }
}
