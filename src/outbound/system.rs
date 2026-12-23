//! Reads the Windows proxy settings: setup script, automatic detection, then
//! the manual proxy and its exceptions.

use super::{Route, ip, proxy};
use reqwest::Url;
use std::ptr::null;
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::GlobalFree;
use windows_sys::Win32::Networking::WinHttp::*;

pub(super) fn route(url: &Url) -> Route {
    let mut config = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    // The strings that WinHTTP returns are owned by this function.
    let (script, listed, bypass) = unsafe {
        if WinHttpGetIEProxyConfigForCurrentUser(&mut config) == 0 {
            return Route::Direct;
        }
        (
            take(config.lpszAutoConfigUrl),
            take(config.lpszProxy),
            take(config.lpszProxyBypass),
        )
    };
    if (config.fAutoDetect != 0 || script.is_some())
        && let Some(route) = automatic(url, config.fAutoDetect != 0, script.as_deref())
    {
        return route;
    }
    manual(
        url,
        listed.as_deref().unwrap_or_default(),
        bypass.as_deref().unwrap_or_default(),
    )
}

pub(super) fn automatic(url: &Url, detect: bool, script: Option<&str>) -> Option<Route> {
    // One session lets WinHTTP reuse its automatic proxy results.
    static SESSION: OnceLock<usize> = OnceLock::new();
    let wide = |value: &str| value.encode_utf16().chain([0]).collect::<Vec<_>>();
    let script = script.map(wide);
    let target = wide(url.as_str());
    let mut options = WINHTTP_AUTOPROXY_OPTIONS::default();
    if detect {
        options.dwFlags |= WINHTTP_AUTOPROXY_AUTO_DETECT;
        options.dwAutoDetectFlags = WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A;
    }
    if let Some(script) = &script {
        options.dwFlags |= WINHTTP_AUTOPROXY_CONFIG_URL;
        options.lpszAutoConfigUrl = script.as_ptr();
    }
    // The inputs are terminated and outlive the call. The session stays open.
    unsafe {
        let session = *SESSION.get_or_init(|| {
            WinHttpOpen(null(), WINHTTP_ACCESS_TYPE_NO_PROXY, null(), null(), 0) as usize
        });
        if session == 0 {
            return None;
        }
        let mut found = WINHTTP_PROXY_INFO::default();
        if WinHttpGetProxyForUrl(session as *mut _, target.as_ptr(), &mut options, &mut found) == 0
        {
            return None;
        }
        let listed = take(found.lpszProxy);
        let bypass = take(found.lpszProxyBypass);
        Some(manual(
            url,
            listed.as_deref().unwrap_or_default(),
            bypass.as_deref().unwrap_or_default(),
        ))
    }
}

/// # Safety
/// `text` is null or a terminated string allocated by WinHTTP and not yet freed.
unsafe fn take(text: *mut u16) -> Option<String> {
    if text.is_null() {
        return None;
    }
    unsafe {
        let length = (0..).take_while(|&at| *text.add(at) != 0).count();
        let value = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
        GlobalFree(text.cast());
        Some(value).filter(|value| !value.trim().is_empty())
    }
}

/// Reads `host:port` or `http=host:port;https=host:port`.
pub(super) fn manual(url: &Url, listed: &str, bypass: &str) -> Route {
    if bypassed(url, bypass) {
        return Route::Direct;
    }
    listed
        .split([';', ' '])
        .filter(|entry| !entry.is_empty())
        .find_map(|entry| match entry.split_once('=') {
            Some((scheme, address)) => scheme.eq_ignore_ascii_case(url.scheme()).then_some(address),
            None => Some(entry),
        })
        .map_or(Route::Direct, proxy)
}

fn bypassed(url: &Url, list: &str) -> bool {
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let with_port = format!("{host}:{}", url.port_or_known_default().unwrap_or_default());
    list.to_ascii_lowercase()
        .split([';', ',', ' '])
        .filter(|entry| !entry.is_empty())
        .any(|entry| {
            if entry == "<local>" {
                return !host.contains('.') && ip(&host).is_none();
            }
            let entry = match entry.split_once("://") {
                Some((scheme, _)) if scheme != url.scheme() => return false,
                Some((_, entry)) => entry,
                None => entry,
            };
            wildcard(entry, &host) || wildcard(entry, &with_port)
        })
}

fn wildcard(pattern: &str, text: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == text,
        Some((start, rest)) => text.strip_prefix(start).is_some_and(|text| {
            text.char_indices()
                .map(|(at, _)| at)
                .chain([text.len()])
                .any(|at| wildcard(rest, &text[at..]))
        }),
    }
}
