//! Requests without a chosen proxy go through WinHTTP.

use super::{Call, Error};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, GetLastError};
use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::w;
use zeroize::Zeroizing;

pub(super) const DIRECT: WINHTTP_ACCESS_TYPE = WINHTTP_ACCESS_TYPE_NO_PROXY;
/// Windows also handles setup scripts and proxy sign-in here.
pub(super) const SYSTEM: WINHTTP_ACCESS_TYPE = WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY;

struct HttpHandle(*mut c_void);

impl HttpHandle {
    fn open(raw: *mut c_void) -> Result<Self, Error> {
        if raw.is_null() {
            Err(Error::Transport)
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for HttpHandle {
    fn drop(&mut self) {
        // The handle is valid and exclusively owned by this value.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

pub(super) fn send(call: &Call<'_>, access: WINHTTP_ACCESS_TYPE) -> Result<Vec<u8>, Error> {
    let &Call {
        host,
        port,
        route,
        method,
        headers,
        response_limit,
        phase_timeout_ms,
        signs,
        cookies,
    } = call;
    let timeout = i32::try_from(phase_timeout_ms).map_err(|_| Error::Transport)?;
    let wide = |value: &str| value.encode_utf16().chain([0]).collect::<Vec<_>>();
    let host = wide(host);
    let route = wide(route);
    // Headers can hold a credential, so this is cleared and never grows.
    let size = |(name, value): &(&str, &str)| name.len() + value.len() + 4;
    let size = headers.iter().map(size).sum::<usize>() + 64;
    let mut encoded = Zeroizing::new(Vec::with_capacity(size));
    let (verb, data) = match method.body() {
        None => (w!("GET"), &[][..]),
        Some((kind, data)) => {
            for text in ["Content-Type: ", kind, "\r\n"] {
                encoded.extend(text.encode_utf16());
            }
            (w!("POST"), data)
        }
    };
    for &(name, value) in headers {
        encoded.extend(
            name.encode_utf16()
                .chain([58, 32])
                .chain(value.encode_utf16())
                .chain([13, 10]),
        );
    }
    let header_len = encoded.len() as u32;
    let header = if encoded.is_empty() {
        null()
    } else {
        encoded.push(0);
        encoded.as_ptr()
    };
    let body = if data.is_empty() {
        null()
    } else {
        data.as_ptr().cast()
    };
    let body_len = u32::try_from(data.len()).map_err(|_| Error::Transport)?;
    let deadline = Instant::now() + Duration::from_millis(4 * u64::from(phase_timeout_ms));
    // WinHTTP uses the OS certificate store. Strings are terminated;
    // the handles remain alive for the duration of each dependent request.
    unsafe {
        let session = HttpHandle::open(WinHttpOpen(
            w!("Token Monitor Rust"),
            access,
            null(),
            null(),
            0,
        ))?;
        if WinHttpSetTimeouts(session.0, timeout, timeout, timeout, timeout) == 0 {
            return Err(Error::Transport);
        }
        let connection = HttpHandle::open(WinHttpConnect(session.0, host.as_ptr(), port, 0))?;
        let request = HttpHandle::open(WinHttpOpenRequest(
            connection.0,
            verb,
            route.as_ptr(),
            null(),
            null(),
            null(),
            if call.secure() {
                WINHTTP_FLAG_SECURE
            } else {
                0
            },
        ))?;
        let redirect_policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        let disable_features = WINHTTP_DISABLE_COOKIES;
        if WinHttpSetOption(
            request.0,
            WINHTTP_OPTION_REDIRECT_POLICY,
            (&redirect_policy as *const u32).cast(),
            4,
        ) == 0
            || WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_DISABLE_FEATURE,
                (&disable_features as *const u32).cast(),
                4,
            ) == 0
            || WinHttpSendRequest(request.0, header, header_len, body, body_len, body_len, 0) == 0
            || WinHttpReceiveResponse(request.0, null_mut()) == 0
        {
            return Err(Error::Transport);
        }
        let mut status = 0_u32;
        let mut length = 4;
        if WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&mut status as *mut u32).cast(),
            &mut length,
            null_mut(),
        ) == 0
        {
            return Err(Error::Transport);
        }
        let header = |query, name| {
            let mut text = [0_u16; 64];
            let mut length = size_of_val(&text) as u32;
            let found = WinHttpQueryHeaders(
                request.0,
                query,
                name,
                text.as_mut_ptr().cast(),
                &mut length,
                null_mut(),
            ) != 0;
            String::from_utf16_lossy(&text[..length as usize / 2 * usize::from(found)])
        };
        for &(name, value, status) in signs {
            if header(WINHTTP_QUERY_CUSTOM, wide(name).as_ptr()) == value {
                return Err(Error::Status(status));
            }
        }
        if !super::readable(call.host, status) {
            let after = header(WINHTTP_QUERY_RETRY_AFTER, null());
            return Err(Error::status(status, Some(&after)));
        }
        if let Some(cookies) = cookies {
            // Each call moves the index to the next header of this name.
            let mut index = 0;
            let mut text = Zeroizing::new(vec![0_u16; 4096]);
            loop {
                let room = size_of_val(&**text) as u32;
                let mut length = room;
                let found = WinHttpQueryHeaders(
                    request.0,
                    WINHTTP_QUERY_SET_COOKIE,
                    null(),
                    text.as_mut_ptr().cast(),
                    &mut length,
                    &mut index,
                );
                if found == 0 {
                    // A longer one says how much room it needs.
                    if GetLastError() == ERROR_INSUFFICIENT_BUFFER && length > room {
                        text = Zeroizing::new(vec![0; length as usize / 2 + 1]);
                        continue;
                    }
                    break;
                }
                let text = String::from_utf16_lossy(&text[..length as usize / 2]);
                cookies.borrow_mut().push(Zeroizing::new(text));
            }
        }
        let mut response = Vec::new();
        let mut buffer = [0_u8; 8192];
        while Instant::now() < deadline {
            let mut read = 0_u32;
            if WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            ) == 0
                || Instant::now() >= deadline
            {
                return Err(Error::Transport);
            }
            if read == 0 {
                return Ok(response);
            }
            if response.len() + read as usize > response_limit {
                return Err(Error::Transport);
            }
            response.extend_from_slice(&buffer[..read as usize]);
        }
        Err(Error::Transport)
    }
}
