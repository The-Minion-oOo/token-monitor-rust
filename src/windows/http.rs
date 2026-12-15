use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::w;

pub(super) const RESPONSE_LIMIT: usize = 128 * 1024;
const TIMEOUT_MS: u32 = 4_000;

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
    match auth {
        Some(Auth::Bearer(key, user)) => {
            let bearer = format!("Bearer {key}");
            let mut headers = vec![("Authorization", bearer.as_str())];
            headers.extend(user.map(|user| ("New-Api-User", user)));
            request(host, port, route, Method::Get, &headers, RESPONSE_LIMIT)
        }
        Some(Auth::ApiKey(key)) => request(
            host,
            port,
            route,
            Method::Get,
            &[("X-API-Key", key)],
            RESPONSE_LIMIT,
        ),
        None => request(host, port, route, Method::Get, &[], RESPONSE_LIMIT),
    }
}

#[derive(Clone, Copy)]
pub(super) enum Method<'a> {
    Get,
    PostJson(&'a [u8]),
}

pub(super) fn request(
    host: &str,
    port: u16,
    route: &str,
    method: Method<'_>,
    headers: &[(&str, &str)],
    response_limit: usize,
) -> Result<Vec<u8>, Error> {
    request_bounded(
        host,
        port,
        route,
        method,
        headers,
        response_limit,
        TIMEOUT_MS,
    )
}

pub(super) fn request_bounded(
    host: &str,
    port: u16,
    route: &str,
    method: Method<'_>,
    headers: &[(&str, &str)],
    response_limit: usize,
    phase_timeout_ms: u32,
) -> Result<Vec<u8>, Error> {
    let timeout = i32::try_from(phase_timeout_ms).map_err(|_| Error::Transport)?;
    let wide = |value: &str| value.encode_utf16().chain([0]).collect::<Vec<_>>();
    let host = wide(host);
    let route = wide(route);
    let mut encoded = Vec::new();
    let (verb, data) = match method {
        Method::Get => (w!("GET"), &[][..]),
        Method::PostJson(data) => {
            encoded.extend("Content-Type: application/json\r\n".encode_utf16());
            (w!("POST"), data)
        }
    };
    for &(name, value) in headers {
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || !value.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
        {
            return Err(Error::Transport);
        }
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
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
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
            WINHTTP_FLAG_SECURE,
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
