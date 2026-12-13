use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::w;

const RESPONSE_LIMIT: usize = 128 * 1024;
const TIMEOUT_MS: i32 = 4_000;

pub(super) enum Error {
    Transport,
    Status(u32),
}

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

pub(super) fn get(host: &str, route: &str, bearer: Option<&str>) -> Result<Vec<u8>, Error> {
    get_at(host, 443, route, bearer.map(|key| Auth::Bearer(key, None)))
}

pub(super) enum Auth<'a> {
    Bearer(&'a str, Option<&'a str>),
    ApiKey(&'a str),
}

pub(super) fn get_at(
    host: &str,
    port: u16,
    route: &str,
    auth: Option<Auth<'_>>,
) -> Result<Vec<u8>, Error> {
    let wide = |value: &str| value.encode_utf16().chain([0]).collect::<Vec<_>>();
    let host = wide(host);
    let route = wide(route);
    let headers = auth.map(|auth| {
        let (prefix, key, user) = match auth {
            Auth::Bearer(key, user) => ("Authorization: Bearer ", key, user),
            Auth::ApiKey(key) => ("X-API-Key: ", key, None),
        };
        let mut headers: Vec<_> = prefix
            .encode_utf16()
            .chain(key.encode_utf16())
            .chain([13, 10])
            .collect();
        if let Some(user) = user {
            headers.extend(
                "New-Api-User: "
                    .encode_utf16()
                    .chain(user.encode_utf16())
                    .chain([13, 10]),
            );
        }
        headers.push(0);
        headers
    });
    let (header, header_len) = headers.as_ref().map_or((null(), 0), |header| {
        (header.as_ptr(), (header.len() - 1) as u32)
    });
    let deadline = Instant::now() + Duration::from_secs(16);
    // WinHTTP uses the OS certificate store. Strings are terminated;
    // the handles remain alive for the duration of each dependent request.
    unsafe {
        let session = HttpHandle::open(WinHttpOpen(
            w!("Token Monitor Rust"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        if WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS) == 0 {
            return Err(Error::Transport);
        }
        let connection = HttpHandle::open(WinHttpConnect(session.0, host.as_ptr(), port, 0))?;
        let request = HttpHandle::open(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            route.as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let redirect_policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        if WinHttpSetOption(
            request.0,
            WINHTTP_OPTION_REDIRECT_POLICY,
            (&redirect_policy as *const u32).cast(),
            4,
        ) == 0
            || WinHttpSendRequest(request.0, header, header_len, null(), 0, 0, 0) == 0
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
        if status != 200 {
            return Err(Error::Status(status));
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
            {
                return Err(Error::Transport);
            }
            if read == 0 {
                return Ok(response);
            }
            if response.len() + read as usize > RESPONSE_LIMIT {
                return Err(Error::Transport);
            }
            response.extend_from_slice(&buffer[..read as usize]);
        }
        Err(Error::Transport)
    }
}
