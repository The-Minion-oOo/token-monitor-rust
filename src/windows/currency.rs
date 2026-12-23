mod feed;

use super::{appearance::muted, profile_json};
use crate::desktop_locale::{Language, Text};
use chrono::{DateTime, NaiveDate, Utc};
use eframe::egui::{self, Context, RichText, Ui};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

const RETRY_DELAY: Duration = Duration::from_secs(15 * 60);

// Display symbols and approximate initial rates for the pinned reference release.
const CURRENCIES: [Currency; 14] = [
    Currency::new("USD", "$", 1.0, 2),
    Currency::new("AUD", "A$", 1.44, 2),
    Currency::new("BRL", "R$", 5.51, 2),
    Currency::new("CAD", "CA$", 1.41, 2),
    Currency::new("CHF", "CHF ", 0.82, 2),
    Currency::new("CNY", "¥", 6.8, 2),
    Currency::new("EUR", "€", 0.89, 2),
    Currency::new("GBP", "£", 0.74, 2),
    Currency::new("HKD", "HK$", 7.8, 2),
    Currency::new("INR", "₹", 93.62, 2),
    Currency::new("JPY", "JP¥", 158.0, 0),
    Currency::new("KRW", "₩", 1380.0, 0),
    Currency::new("SGD", "S$", 1.28, 2),
    Currency::new("TWD", "NT$", 31.5, 2),
];

#[derive(Clone, Copy, PartialEq)]
struct Currency {
    code: &'static str,
    symbol: &'static str,
    initial_rate: f64,
    digits: u32,
}

impl Currency {
    const fn new(code: &'static str, symbol: &'static str, initial_rate: f64, digits: u32) -> Self {
        Self {
            code,
            symbol,
            initial_rate,
            digits,
        }
    }

    fn find(code: &str) -> Self {
        CURRENCIES
            .iter()
            .copied()
            .find(|currency| currency.code == code)
            .unwrap_or(CURRENCIES[0])
    }
}

pub(super) fn codes() -> impl Iterator<Item = &'static str> {
    CURRENCIES.iter().map(|currency| currency.code)
}

pub(super) fn price_digits(code: &str) -> Option<u32> {
    CURRENCIES
        .iter()
        .find(|currency| currency.code == code)
        .map(|currency| currency.digits)
}

pub(super) fn recorded_price(code: &str, hundredths: u64) -> String {
    let currency = Currency::find(code);
    let whole = hundredths / 100;
    let fraction = hundredths % 100;
    if currency.digits == 0 && fraction == 0 {
        format!("{}{whole} {code}", currency.symbol)
    } else {
        format!("{}{whole}.{fraction:02} {code}", currency.symbol)
    }
}

fn valid_rate(rate: f64) -> bool {
    rate.is_finite() && rate > 0.0
}

#[derive(Deserialize, Serialize)]
struct RateCache {
    date: NaiveDate,
    fetched_at: DateTime<Utc>,
    rates: BTreeMap<String, f64>,
}

impl RateCache {
    fn is_complete(&self) -> bool {
        CURRENCIES
            .iter()
            .all(|spec| self.rates.get(spec.code).copied().is_some_and(valid_rate))
    }

    fn fresh(&self, now: DateTime<Utc>) -> bool {
        let age = now - self.fetched_at;
        self.date == now.date_naive()
            || (age >= chrono::TimeDelta::zero() && age < chrono::TimeDelta::days(1))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Profile {
    currency: String,
    overrides: BTreeMap<String, f64>,
    cache: Option<RateCache>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            currency: "USD".into(),
            overrides: BTreeMap::new(),
            cache: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Usd,
    Manual,
    Saved(NaiveDate),
    Initial,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Display {
    currency: Currency,
    rate: f64,
    source: Source,
}

impl Display {
    pub(super) fn is_converted(self) -> bool {
        self.currency.code != "USD"
    }

    pub(super) fn cost(self, usd: f64, tokens: u128, unpriced: u128) -> String {
        self.localized_cost(Language::English, usd, tokens, unpriced)
    }

    pub(super) fn reported_cost(self, usd: f64, tokens: u128, unpriced: u128) -> String {
        let mut result = self.cost(usd, tokens, unpriced);
        if unpriced != 0 && unpriced < tokens {
            result.push_str(" (partial)");
        }
        result
    }

    pub(super) fn dashboard_cost(self, language: Language, usd: f64) -> String {
        let amount = usd * self.rate;
        let minimum = if self.currency.code == "USD" {
            10.0
        } else {
            1.0
        };
        let digits = if self.currency.digits > 0 && amount.abs() < minimum {
            4
        } else {
            self.currency.digits
        };
        format!(
            "{}{}",
            self.currency.symbol,
            language.decimal(fixed(amount, digits)),
        )
    }

    pub(super) fn compact_dashboard_cost(
        self,
        language: Language,
        usd: f64,
        units: super::detail_tokens::Mode,
    ) -> String {
        units.compact_amount(usd * self.rate, language).map_or_else(
            || self.dashboard_cost(language, usd),
            |cost| format!("{}{cost}", self.currency.symbol),
        )
    }

    pub(super) fn localized_cost(
        self,
        language: Language,
        usd: f64,
        tokens: u128,
        unpriced: u128,
    ) -> String {
        if usd == 0.0 && unpriced > 0 && unpriced == tokens {
            return language.text(Text::NoPricing).into();
        }
        let amount = usd * self.rate;
        if self.currency.code == "USD" || !amount.is_finite() {
            // Keep the existing Windows precision for small USD estimates.
            return match usd {
                cost if cost > 0.0 && cost < 0.000001 => language.text(Text::LessThan).replace(
                    "{amount}",
                    &format!("${} USD", language.decimal("0.000001".into())),
                ),
                cost if cost > 0.0 && cost < 0.01 => format!(
                    "${} USD",
                    language.decimal(format!("{cost:.6}").trim_end_matches('0').to_owned()),
                ),
                cost => format!("${} USD", language.decimal(format!("{cost:.2}"))),
            };
        }
        let amount = fixed(amount, 6).parse::<f64>().unwrap_or(amount);
        let digits = if self.currency.digits == 0 || amount >= 1.0 {
            self.currency.digits
        } else {
            4
        };
        format!(
            "{}{} {}",
            self.currency.symbol,
            language.decimal(fixed(amount, digits)),
            self.currency.code
        )
    }

    pub(super) fn source_label(self) -> String {
        let label = match self.source {
            Source::Usd => return "Costs in USD".into(),
            Source::Manual => "Manual rate".into(),
            Source::Saved(day) => format!("Downloaded rate · {day}"),
            Source::Initial => "Built-in estimate".into(),
        };
        format!("{label} · 1 USD = {} {}", self.rate, self.currency.code)
    }
}

// Round the binary value at the requested decimal boundary, including exact
// half ties the reference renderer rounds toward the larger value.
fn fixed(value: f64, digits: u32) -> String {
    if !value.is_finite() || value >= 1e21 {
        return format!("{value:e}");
    }
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1 << 52) - 1);
    let significand = fraction | (u64::from(exponent != 0) << 52);
    let scale = 10_u128.pow(digits);
    let scaled = u128::from(significand) * scale;
    let shift = 1075 - exponent.max(1);
    let rounded = match shift {
        ..=0 => scaled << -shift,
        1..128 => (scaled >> shift) + ((scaled >> (shift - 1)) & 1),
        _ => 0,
    };
    if digits == 0 {
        rounded.to_string()
    } else {
        format!(
            "{}.{:0width$}",
            rounded / scale,
            rounded % scale,
            width = digits as usize
        )
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct BillingRates {
    display: Display,
    rates: [f64; CURRENCIES.len()],
}

impl BillingRates {
    pub(super) fn display(self) -> Display {
        self.display
    }

    pub(super) fn recorded_usd(self, hundredths: u64, code: &str) -> Option<f64> {
        let index = CURRENCIES
            .iter()
            .position(|currency| currency.code == code)?;
        let value = (hundredths as f64 / 100.0) / self.rates[index];
        value.is_finite().then_some(value)
    }
}

pub(super) struct Settings {
    path: PathBuf,
    saved: Profile,
    draft: Currency,
    input: String,
    pending: Option<Receiver<Result<RateCache, ()>>>,
    retry_at: Option<Instant>,
    unreadable: bool,
    message: Option<&'static str>,
}

impl Settings {
    pub(super) fn open(root: &Path) -> Self {
        let mut settings = Self {
            path: root.join("display-currency.json"),
            saved: Profile::default(),
            draft: CURRENCIES[0],
            input: String::new(),
            pending: None,
            retry_at: None,
            unreadable: false,
            message: None,
        };
        if settings.load().is_err() {
            settings.unreadable = true;
            settings.message = Some("Could not read saved currency settings.");
        }
        settings
    }

    fn load(&mut self) -> io::Result<()> {
        let mut saved = profile_json::read::<Profile>(&self.path)?;
        let draft = Currency::find(&saved.currency);
        draft.code.clone_into(&mut saved.currency);
        saved.overrides.retain(|code, rate| {
            Currency::find(code).code == code && code != "USD" && valid_rate(*rate)
        });
        saved.cache = saved.cache.filter(RateCache::is_complete);
        self.input = saved
            .overrides
            .get(draft.code)
            .map_or_else(String::new, ToString::to_string);
        self.draft = draft;
        self.saved = saved;
        self.unreadable = false;
        Ok(())
    }

    pub(super) fn display(&self) -> Display {
        self.display_for(&self.saved.currency)
    }

    pub(super) fn billing_rates(&self) -> BillingRates {
        BillingRates {
            display: self.display(),
            rates: CURRENCIES.map(|currency| self.display_for(currency.code).rate),
        }
    }

    fn display_for(&self, code: &str) -> Display {
        let currency = Currency::find(code);
        let (rate, source) = if currency.code == "USD" {
            (1.0, Source::Usd)
        } else if let Some(&rate) = self.saved.overrides.get(currency.code) {
            (rate, Source::Manual)
        } else if let Some(cache) = &self.saved.cache
            && let Some(&rate) = cache.rates.get(currency.code)
        {
            (rate, Source::Saved(cache.date))
        } else {
            (currency.initial_rate, Source::Initial)
        };
        Display {
            currency,
            rate,
            source,
        }
    }

    fn automatic(&self) -> bool {
        self.saved.currency != "USD" && !self.saved.overrides.contains_key(&self.saved.currency)
    }

    fn save(&mut self) -> Result<&'static str, &'static str> {
        let field = self.input.trim();
        let rate = if self.draft.code == "USD" || field.is_empty() {
            None
        } else {
            Some(
                field
                    .parse::<f64>()
                    .ok()
                    .filter(|rate| valid_rate(*rate))
                    .ok_or("Enter a positive rate or leave the field blank.")?,
            )
        };
        let mut saved_message = "Currency saved.";
        if self.unreadable {
            // The file may hold manual rates that never reached this window.
            match self.load() {
                Ok(()) => {
                    return Err("Loaded the saved currency settings. Check them and save again.");
                }
                Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                    profile_json::set_aside(&self.path)
                        .map_err(|_| "Could not save currency settings.")?;
                    self.unreadable = false;
                    saved_message =
                        "Currency saved. The unreadable settings file was kept beside the new one.";
                }
                Err(_) => return Err("Could not read saved currency settings. Try again."),
            }
        }
        let previous = self.saved.overrides.remove(self.draft.code);
        if let Some(rate) = rate {
            self.saved.overrides.insert(self.draft.code.into(), rate);
        }
        let previous_currency = std::mem::replace(&mut self.saved.currency, self.draft.code.into());
        if profile_json::write(&self.path, &self.saved).is_err() {
            self.saved.currency = previous_currency;
            self.saved.overrides.remove(self.draft.code);
            if let Some(rate) = previous {
                self.saved.overrides.insert(self.draft.code.into(), rate);
            }
            return Err("Could not save currency settings.");
        }
        self.retry_at = None;
        Ok(saved_message)
    }

    fn refresh(&mut self, ctx: &Context) {
        let (sender, receiver) = channel();
        let ctx = ctx.clone();
        if thread::Builder::new()
            .name("exchange-rates".into())
            .spawn(move || {
                let _ = sender.send(feed::fetch());
                ctx.request_repaint_of(eframe::egui::ViewportId::ROOT);
            })
            .is_ok()
        {
            self.pending = Some(receiver);
            self.message = Some("Refreshing exchange rates…");
        } else {
            self.finish(Err(()));
        }
    }

    fn finish(&mut self, result: Result<RateCache, ()>) {
        self.pending = None;
        self.retry_at = Some(Instant::now() + RETRY_DELAY);
        self.message = Some(match result {
            Ok(cache)
                if self
                    .saved
                    .cache
                    .as_ref()
                    .is_some_and(|saved| cache.date < saved.date) =>
            {
                "The feed returned older rates. Using the last downloaded rate."
            }
            Ok(cache) => {
                self.saved.cache = Some(cache);
                if !self.unreadable && profile_json::write(&self.path, &self.saved).is_ok() {
                    "Exchange rates refreshed."
                } else {
                    "Exchange rates refreshed. Could not save them for offline use."
                }
            }
            Err(()) => "Could not refresh exchange rates. Using the available rate.",
        });
    }

    pub(super) fn poll(&mut self, ctx: &Context) {
        if let Some(job) = &self.pending {
            match job.try_recv() {
                Ok(result) => self.finish(result),
                Err(TryRecvError::Disconnected) => self.finish(Err(())),
                Err(TryRecvError::Empty) => (),
            }
        }
        if self.pending.is_none()
            && self.automatic()
            && self.retry_at.is_none_or(|next| Instant::now() >= next)
            && self
                .saved
                .cache
                .as_ref()
                .is_none_or(|cache| !cache.fresh(Utc::now()))
        {
            self.refresh(ctx);
        }
    }

    pub(super) fn ui(&mut self, ui: &mut Ui) {
        ui.heading("Display currency");
        let previous = self.draft.code;
        ui.horizontal(|ui| {
            ui.label("Currency");
            egui::ComboBox::from_id_salt("currency")
                .selected_text(self.draft.code)
                .show_ui(ui, |ui| {
                    for currency in CURRENCIES {
                        if ui
                            .selectable_label(self.draft.code == currency.code, currency.code)
                            .clicked()
                        {
                            self.draft = currency;
                        }
                    }
                });
        });
        if self.draft.code != previous {
            self.input = self
                .saved
                .overrides
                .get(self.draft.code)
                .map_or_else(String::new, ToString::to_string);
        }
        if self.draft.code != "USD" {
            ui.add_space(8.0);
            let rate_label = ui.label(format!("Manual exchange rate to {}", self.draft.code));
            ui.horizontal(|ui| {
                ui.label("1 USD =");
                ui.add(
                    egui::TextEdit::singleline(&mut self.input)
                        .hint_text("Automatic")
                        .desired_width(115.0)
                        .char_limit(32),
                )
                .labelled_by(rate_label.id);
                ui.label(self.draft.code);
            });
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Save currency").clicked() {
                self.message = Some(self.save().unwrap_or_else(|error| error));
            }
            if ui
                .add_enabled(
                    self.automatic() && self.pending.is_none(),
                    egui::Button::new("Refresh rates"),
                )
                .clicked()
            {
                self.refresh(ui.ctx());
            }
        });
        ui.add_space(10.0);
        ui.label(RichText::new(self.display().source_label()).color(muted(ui)));
        if let Some(message) = self.message {
            ui.label(RichText::new(message).color(muted(ui)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn view(code: &str, rate: f64) -> Display {
        Display {
            currency: Currency::find(code),
            rate,
            source: Source::Manual,
        }
    }

    #[test]
    fn matches_reference_rounding_without_changing_existing_usd_labels() {
        for (code, rate, usd, expected) in [
            ("USD", 1.0, 0.003, "$0.003 USD"),
            ("EUR", 0.9, 3.0, "€2.70 EUR"),
            ("EUR", 1.0, 1.125, "€1.13 EUR"),
            ("EUR", 0.25, 3.0, "€0.7500 EUR"),
            ("JPY", 155.5, 3.0, "JP¥467 JPY"),
            ("KRW", 1380.0, 0.0005, "₩1 KRW"),
        ] {
            assert_eq!(view(code, rate).cost(usd, 400, 0), expected);
        }
        assert_eq!(view("EUR", 0.9).cost(0.0, 400, 400), "No pricing available");
        assert_eq!(view("EUR", 0.9).cost(0.0, 400, 0), "€0.0000 EUR");
    }

    #[test]
    fn unreadable_settings_are_not_replaced_by_defaults() {
        use std::os::windows::fs::OpenOptionsExt;

        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(root.path());
        let path = settings.path.clone();
        settings.draft = Currency::find("EUR");
        settings.input = "0.9".into();
        settings.save().unwrap();
        let saved = fs::read(&path).unwrap();
        let downloaded = || {
            Ok(RateCache {
                date: Utc::now().date_naive(),
                fetched_at: Utc::now(),
                rates: CURRENCIES
                    .iter()
                    .map(|c| (c.code.into(), c.initial_rate))
                    .collect(),
            })
        };

        let locked = fs::File::options()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let mut settings = Settings::open(root.path());
        settings.draft = Currency::find("JPY");
        assert!(settings.save().is_err());
        drop(locked);
        settings.finish(downloaded());
        assert_eq!(fs::read(&path).unwrap(), saved);
        // The first save after the file is readable loads it for review.
        assert!(settings.save().is_err());
        assert_eq!(fs::read(&path).unwrap(), saved);
        assert_eq!(settings.display().cost(3.0, 400, 0), "€2.70 EUR");

        fs::write(&path, "{\"overrides\":{\"EUR\":0.9}").unwrap();
        let corrupt = fs::read(&path).unwrap();
        let mut settings = Settings::open(root.path());
        settings.finish(downloaded());
        assert_eq!(fs::read(&path).unwrap(), corrupt);
        settings.draft = Currency::find("JPY");
        settings.save().unwrap();
        let kept = root.path().join("display-currency.unreadable-1.json");
        assert_eq!(fs::read(kept).unwrap(), corrupt);
        assert_eq!(Settings::open(root.path()).saved.currency, "JPY");
    }

    #[test]
    fn manual_rate_reopens_and_failed_refresh_keeps_the_last_download() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "token-monitor-currency-{}-{nonce}",
            std::process::id()
        ));
        let mut settings = Settings::open(&root);
        let mut rates: BTreeMap<_, _> = CURRENCIES
            .iter()
            .map(|c| (c.code.into(), c.initial_rate))
            .collect();
        rates.insert("EUR".into(), 0.75);
        let yesterday = Utc::now() - chrono::TimeDelta::days(2);
        settings.finish(Ok(RateCache {
            date: yesterday.date_naive(),
            fetched_at: yesterday,
            rates,
        }));
        assert!(!settings.saved.cache.as_ref().unwrap().fresh(Utc::now()));
        settings.draft = Currency::find("EUR");
        settings.input = "0.9".into();
        settings.save().unwrap();
        let mut settings = Settings::open(&root);
        assert_eq!(settings.display().cost(3.0, 400, 0), "€2.70 EUR");
        assert!(!settings.automatic());
        settings.input = "NaN".into();
        assert!(settings.save().is_err());
        settings.input.clear();
        settings.save().unwrap();
        let mut older_rates = settings.saved.cache.as_ref().unwrap().rates.clone();
        older_rates.insert("EUR".into(), 0.70);
        settings.finish(Ok(RateCache {
            date: yesterday.date_naive().pred_opt().unwrap(),
            fetched_at: Utc::now(),
            rates: older_rates,
        }));
        assert_eq!(settings.saved.cache.as_ref().unwrap().fetched_at, yesterday);
        settings.finish(Err(()));
        assert!(settings.automatic());
        assert_eq!(settings.display().cost(3.0, 400, 0), "€2.25 EUR");
        assert_eq!(
            Settings::open(&root).display().cost(3.0, 400, 0),
            "€2.25 EUR"
        );
        fs::remove_file(settings.path).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
