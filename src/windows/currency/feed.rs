use super::super::http;
use super::{CURRENCIES, RateCache, valid_rate};
use chrono::{NaiveDate, Utc};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) fn fetch() -> Result<RateCache, ()> {
    let sources = [
        (
            "cdn.jsdelivr.net",
            "/npm/@fawazahmed0/currency-api@latest/v1/currencies/usd.json",
        ),
        ("latest.currency-api.pages.dev", "/v1/currencies/usd.json"),
    ];
    for (host, route) in sources {
        if let Ok(bytes) = http::get_public(host, route)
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
