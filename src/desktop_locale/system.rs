#[cfg(windows)]
pub(super) fn preferred_languages() -> Vec<String> {
    use std::ptr;
    use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};

    let mut count = 0;
    let mut units = 0;
    // A null buffer asks Windows for the required UTF-16 length.
    if unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, ptr::null_mut(), &mut units)
    } == 0
        || !(2..=4096).contains(&units)
    {
        return Vec::new();
    }
    let mut buffer = vec![0; units as usize];
    // The initialized allocation spans the advertised size, and Windows fills the list.
    if unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            buffer.as_mut_ptr(),
            &mut units,
        )
    } == 0
    {
        return Vec::new();
    }
    buffer
        .split(|unit| *unit == 0)
        .take_while(|name| !name.is_empty())
        .filter_map(|name| String::from_utf16(name).ok())
        .collect()
}

#[cfg(target_os = "macos")]
pub(super) fn preferred_languages() -> Vec<String> {
    objc2_foundation::NSLocale::preferredLanguages()
        .iter()
        .map(|name| name.to_string())
        .collect()
}

#[cfg(target_os = "linux")]
pub(super) fn preferred_languages() -> Vec<String> {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|key| std::env::var(key).ok().filter(|locale| !locale.is_empty()));
    if locale
        .as_deref()
        .is_some_and(|locale| matches!(locale.split(['.', '@']).next(), Some("C" | "POSIX")))
    {
        return Vec::new();
    }
    let preferred = std::env::var("LANGUAGE").unwrap_or_default();
    preferred
        .split(':')
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .chain(locale)
        .collect()
}
