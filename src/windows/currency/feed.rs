use super::{CURRENCIES, RateCache, valid_rate};
use chrono::{NaiveDate, Utc};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::{core::PCWSTR, w};

const RESPONSE_LIMIT: usize = 128 * 1024;
const TIMEOUT_MS: i32 = 4_000;

pub(super) fn fetch() -> Result<RateCache, ()> {
    let sources = [
        (
            w!("cdn.jsdelivr.net"),
            w!("/npm/@fawazahmed0/currency-api@latest/v1/currencies/usd.json"),
        ),
        (
            w!("latest.currency-api.pages.dev"),
            w!("/v1/currencies/usd.json"),
        ),
    ];
    for (host, route) in sources {
        if let Ok(bytes) = download(host, route)
            && let Ok(cache) = parse(&bytes)
        {
            return Ok(cache);
        }
    }
    Err(())
}

#[derive(Deserialize)]
struct Rates {
    date: NaiveDate,
    usd: Value,
}

fn parse(bytes: &[u8]) -> Result<RateCache, ()> {
    let Rates { date, usd } = serde_json::from_slice(bytes).map_err(|_| ())?;
    let mut rates = BTreeMap::from([("USD".into(), 1.0)]);
    for currency in CURRENCIES.iter().skip(1) {
        let rate = usd
            .get(currency.code.to_ascii_lowercase())
            .and_then(Value::as_f64)
            .filter(|rate| valid_rate(*rate))
            .ok_or(())?;
        rates.insert(currency.code.into(), rate);
    }
    Ok(RateCache {
        date,
        fetched_at: Utc::now(),
        rates,
    })
}

struct HttpHandle(*mut c_void);

impl HttpHandle {
    fn open(raw: *mut c_void) -> Result<Self, ()> {
        if raw.is_null() {
            Err(())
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

fn download(host: PCWSTR, route: PCWSTR) -> Result<Vec<u8>, ()> {
    let deadline = Instant::now() + Duration::from_secs(16);
    // WinHTTP uses the OS certificate store. Strings are static and terminated;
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
            return Err(());
        }
        let connection = HttpHandle::open(WinHttpConnect(session.0, host, 443, 0))?;
        let request = HttpHandle::open(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            route,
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
            || WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(request.0, null_mut()) == 0
        {
            return Err(());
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
            || status != 200
        {
            return Err(());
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
                return Err(());
            }
            if read == 0 {
                return Ok(response);
            }
            if response.len() + read as usize > RESPONSE_LIMIT {
                return Err(());
            }
            response.extend_from_slice(&buffer[..read as usize]);
        }
        Err(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_all_reference_currencies_and_rejects_a_partial_feed() {
        let usd: BTreeMap<_, _> = CURRENCIES
            .iter()
            .skip(1)
            .map(|currency| (currency.code.to_ascii_lowercase(), currency.initial_rate))
            .collect();
        let mut data = json!({"date": "2026-12-12", "usd": usd});
        assert!(
            parse(&serde_json::to_vec(&data).unwrap())
                .unwrap()
                .is_complete()
        );
        data["usd"]["cad"] = json!(0);
        assert!(parse(&serde_json::to_vec(&data).unwrap()).is_err());
    }
}
