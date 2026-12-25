#[cfg(windows)]
pub(crate) fn preferred_languages() -> Vec<String> {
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

/// The first day of the week in a Windows locale.
#[cfg(windows)]
pub(crate) fn first_weekday(tag: &str) -> Option<chrono::Weekday> {
    use windows_sys::Win32::Globalization::{
        GetLocaleInfoEx, LOCALE_IFIRSTDAYOFWEEK, LOCALE_NOUSEROVERRIDE, LOCALE_RETURN_NUMBER,
    };

    let name: Vec<_> = tag.encode_utf16().chain([0]).collect();
    let mut day = 0_u32;
    // With LOCALE_RETURN_NUMBER Windows writes a u32, whose size counts in UTF-16 units.
    let units = unsafe {
        GetLocaleInfoEx(
            name.as_ptr(),
            LOCALE_IFIRSTDAYOFWEEK | LOCALE_NOUSEROVERRIDE | LOCALE_RETURN_NUMBER,
            (&raw mut day).cast(),
            2,
        )
    };
    (units == 2).then(|| u8::try_from(day).ok()?.try_into().ok())?
}

#[cfg(target_os = "macos")]
pub(crate) fn preferred_languages() -> Vec<String> {
    objc2_foundation::NSLocale::preferredLanguages()
        .iter()
        .map(|name| name.to_string())
        .collect()
}

#[cfg(target_os = "linux")]
pub(crate) fn preferred_languages() -> Vec<String> {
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
