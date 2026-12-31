mod feed;

use super::profile_json;
use crate::desktop_locale::{self, Language, Text, fill, phrase};
use crate::desktop_look::icons;
use crate::desktop_look::rows::{choices, icon_button, menu_with, note, text_edit, undo_switch};
use crate::desktop_ui::Compact;
use chrono::{DateTime, NaiveDate, Utc};
use eframe::egui::{Context, Role, Ui, WidgetInfo};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

const RETRY_DELAY: Duration = Duration::from_secs(15 * 60);
const REFRESH_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

// Display symbols and approximate initial rates for the pinned reference release.
const CURRENCIES: [Currency; 15] = [
    Currency::new("USD - US Dollar", "$", 1.0, 2),
    Currency::new("AUD - Australian Dollar", "A$", 1.44, 2),
    Currency::new("BRL - Brazilian Real", "R$", 5.51, 2),
    Currency::new("CAD - Canadian Dollar", "CA$", 1.41, 2),
    Currency::new("CHF - Swiss Franc", "CHF ", 0.82, 2),
    Currency::new("CNY - Chinese Yuan", "¥", 6.8, 2),
    Currency::new("EUR - Euro", "€", 0.89, 2),
    Currency::new("GBP - British Pound", "£", 0.74, 2),
    Currency::new("HKD - Hong Kong Dollar", "HK$", 7.8, 2),
    Currency::new("INR - Indian Rupee", "₹", 93.62, 2),
    Currency::new("JPY - Japanese Yen", "JP¥", 158.0, 0),
    Currency::new("KRW - South Korean Won", "₩", 1380.0, 0),
    Currency::new("SGD - Singapore Dollar", "S$", 1.28, 2),
    Currency::new("TRY - Turkish Lira", "₺", 51.03, 2),
    Currency::new("TWD - New Taiwan Dollar", "NT$", 31.5, 2),
];

#[derive(Clone, Copy, PartialEq)]
struct Currency {
    /// The code and the name, as in the menus.
    label: &'static str,
    code: &'static str,
    symbol: &'static str,
    initial_rate: f64,
    digits: u32,
}

impl Currency {
    const fn new(
        label: &'static str,
        symbol: &'static str,
        initial_rate: f64,
        digits: u32,
    ) -> Self {
        Self {
            label,
            code: label.split_at(3).0,
            symbol,
            initial_rate,
            digits,
        }
    }

    fn known(code: &str) -> Option<Self> {
        CURRENCIES
            .into_iter()
            .find(|currency| currency.code == code)
    }

    fn find(code: &str) -> Self {
        Self::known(code).unwrap_or(CURRENCIES[0])
    }
}

pub(super) fn codes() -> impl Iterator<Item = &'static str> {
    CURRENCIES.iter().map(|currency| currency.code)
}

/// The code with the name of the currency in English, as the catalog has it.
pub(super) fn label(code: &str) -> &'static str {
    Currency::find(code).label
}

pub(super) fn price_digits(code: &str) -> Option<u32> {
    Currency::known(code).map(|currency| currency.digits)
}

/// An amount the provider wrote in this currency, such as `$12.50`.
pub(super) fn written(code: &str, amount: &str) -> String {
    let known = CURRENCIES.iter().find(|currency| currency.code == code);
    // A service can send more digits than anyone reads.
    let short = amount.parse::<f64>().map(|amount| {
        let hundredths = (amount * 100.0).round() + 0.0;
        format!("{:.2}", hundredths / 100.0)
    });
    let amount = short.as_deref().unwrap_or(amount);
    match (known, amount.strip_prefix('-')) {
        (Some(currency), Some(below)) => format!("-{}{below}", currency.symbol),
        (Some(currency), None) => format!("{}{amount}", currency.symbol),
        (None, _) => format!("{code} {amount}"),
    }
}

pub(super) fn recorded_price(code: &str, hundredths: u64) -> String {
    // A code only a newer version knows stands without a symbol.
    let (symbol, digits) =
        Currency::known(code).map_or(("", 2), |currency| (currency.symbol, currency.digits));
    let whole = hundredths / 100;
    let fraction = hundredths % 100;
    if digits == 0 && fraction == 0 {
        format!("{symbol}{whole} {code}")
    } else {
        format!("{symbol}{whole}.{fraction:02} {code}")
    }
}

/// A recorded price as people say it, such as "$20", "$12.40" or "HK$1,389".
pub(super) fn spoken_price(language: Language, code: &str, hundredths: u64) -> String {
    let whole = language.count(hundredths / 100);
    let fraction = match hundredths % 100 {
        0 => String::new(),
        fraction => language.decimal(format!(".{fraction:02}")),
    };
    match Currency::known(code) {
        Some(currency) => format!("{}{whole}{fraction}", currency.symbol),
        None => format!("{code} {whole}{fraction}"),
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
    /// Whether every currency has a rate. Rates saved by an older version can lack a new one.
    fn complete(&self) -> bool {
        codes().all(|code| self.rates.contains_key(code))
    }

    fn refresh_after(&self, now: DateTime<Utc>) -> Duration {
        if !self.complete() {
            return Duration::ZERO;
        }
        (now - self.fetched_at)
            .to_std()
            .map_or(Duration::ZERO, |age| REFRESH_INTERVAL.saturating_sub(age))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Profile {
    currency: String,
    overrides: BTreeMap<String, f64>,
    cache: Option<RateCache>,
    refresh_while_usd: Option<bool>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            currency: "USD".into(),
            overrides: BTreeMap::new(),
            cache: None,
            refresh_while_usd: None,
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

    pub(super) fn reported_cost(
        self,
        language: Language,
        usd: f64,
        tokens: u128,
        unpriced: u128,
    ) -> String {
        let amount = self.localized_cost(language, usd, tokens, unpriced);
        if unpriced > 0 && crate::scanner_report::known_cost(usd, tokens, unpriced) {
            let unknown = language.fill(
                "{count} unpriced tokens",
                &[("count", &language.count(unpriced))],
            );
            format!("{amount} + {unknown}")
        } else {
            amount
        }
    }

    /// A total for a headline: whole units with grouped thousands.
    pub(super) fn whole_cost(self, language: Language, usd: f64) -> String {
        self.amount(language, usd, 0)
    }

    pub(super) fn dashboard_cost(self, language: Language, usd: f64) -> String {
        self.amount(language, usd, self.currency.digits)
    }

    fn amount(self, language: Language, usd: f64, digits: u32) -> String {
        let amount = language.money(usd * self.rate, digits);
        format!("{}{amount}", self.currency.symbol)
    }

    /// A price in the words of the yearly recap: whole from a hundred on, and short as counts are.
    pub(super) fn recap_cost(self, usd: f64, compact: Compact) -> String {
        match compact.amount(usd * self.rate) {
            Some(amount) => format!("{}{amount}", self.currency.symbol),
            None => self.recap_cost_in_full(usd, usd),
        }
    }

    /// A running price written out. It has cents if where it ends does, so its last digits
    /// don't vanish on the way there.
    pub(super) fn recap_cost_in_full(self, usd: f64, last: f64) -> String {
        let whole = last * self.rate >= 100.0;
        let digits = if whole { 0 } else { self.currency.digits };
        self.amount(Language::English, usd, digits)
    }

    #[cfg(test)]
    pub(super) fn usd() -> Self {
        Self {
            currency: Currency::find("USD"),
            rate: 1.0,
            source: Source::Usd,
        }
    }

    /// The amount behind a price that `dashboard_cost` rounds to zero, to two figures.
    pub(super) fn hidden_amount(self, language: Language, usd: f64) -> Option<String> {
        let amount = usd * self.rate;
        let zero = Language::English
            .money(amount, self.currency.digits)
            .parse()
            == Ok(0.0);
        (amount > 0.0 && zero).then(|| {
            let places = (1.0 - amount.log10().floor()).min(20.0) as usize;
            let amount = language.decimal(format!("{amount:.places$}"));
            format!("{}{amount}", self.currency.symbol)
        })
    }

    /// The cost in about six characters for the Edge Dock rail.
    pub(super) fn short_cost(self, usd: f64, compact: Compact) -> String {
        let amount = usd * self.rate;
        let digits = match amount {
            a if a >= 100.0 => 0,
            a if a >= 10.0 => 1,
            _ => 2,
        };
        let text = Some(amount)
            .filter(|amount| *amount >= 10_000.0)
            .and_then(|amount| compact.amount(amount))
            .unwrap_or_else(|| match self.currency.digits.min(digits) {
                2 => Language::English.money(amount, 2),
                digits => fixed(amount, digits),
            });
        format!("{}{text}", self.currency.symbol)
    }

    /// The cost in a composed readout.
    pub(super) fn layout_cost(
        self,
        usd: f64,
        full: bool,
        digits: Option<u8>,
        compact: Compact,
    ) -> String {
        let amount = usd * self.rate;
        let short = match digits {
            _ if full => None,
            Some(digits) => compact.amount_to(amount, digits),
            None => compact.amount(amount),
        };
        if let Some(text) = short {
            return format!("{}{text}", self.currency.symbol);
        }
        let digits = digits.map_or(self.currency.digits, u32::from);
        self.amount(Language::English, usd, digits)
    }

    /// A price in a ranking: whole from a hundred on.
    pub(super) fn ranked_cost(self, language: Language, usd: f64) -> String {
        match usd * self.rate >= 100.0 {
            true => self.whole_cost(language, usd),
            false => self.dashboard_cost(language, usd),
        }
    }

    /// [`Self::ranked_cost`], short from ten thousand on.
    pub(super) fn short_total(self, usd: f64, compact: Compact) -> String {
        let amount = usd * self.rate;
        let short = (amount >= 10_000.0).then(|| compact.amount_to(amount, 2));
        let Some(text) = short.flatten() else {
            return self.ranked_cost(compact.language, usd);
        };
        let digits = text
            .rfind(|c: char| c.is_ascii_digit())
            .map_or(0, |at| at + 1);
        let (number, unit) = text.split_at(digits);
        // Two decimals at most, without zeros at the end.
        let number = match number.contains('.') {
            true => number.trim_end_matches('0').trim_end_matches('.'),
            false => number,
        };
        format!("{}{number}{unit}", self.currency.symbol)
    }

    pub(super) fn compact_dashboard_cost(self, usd: f64, compact: Compact) -> String {
        compact.amount(usd * self.rate).map_or_else(
            || self.dashboard_cost(compact.language, usd),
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
        if !crate::scanner_report::known_cost(usd, tokens, unpriced) {
            return language.text(Text::NoPricing).into();
        }
        self.dashboard_cost(language, usd)
    }

    pub(super) fn source_label(self, language: Language) -> String {
        let label = match self.source {
            Source::Usd => return language.phrase("Costs in USD").into(),
            Source::Manual => language.phrase("Manual rate").into(),
            Source::Saved(day) => language.fill("Downloaded rate · {day}", &[("day", &day)]),
            Source::Initial => language.phrase("Built-in estimate").into(),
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
    initial: [bool; CURRENCIES.len()],
}

impl BillingRates {
    pub(super) fn display(self) -> Display {
        self.display
    }

    /// Whether showing an amount in this currency takes a rate that comes with the app.
    pub(super) fn estimated(self, code: &str) -> bool {
        code != self.display.currency.code
            && (self.display.source == Source::Initial
                || CURRENCIES
                    .iter()
                    .zip(self.initial)
                    .any(|(currency, initial)| initial && currency.code == code))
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
    /// How the last download went.
    feed: Option<&'static str>,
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
            feed: None,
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
        // Rates saved before a currency was added stay in use. The new one starts at its own rate
        // until the next refresh, which doesn't wait for the saved rates to age.
        saved.cache = saved
            .cache
            .filter(|cache| cache.rates.values().copied().all(valid_rate));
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
            initial: CURRENCIES
                .map(|currency| self.display_for(currency.code).source == Source::Initial),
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

    pub(super) fn code(&self) -> &'static str {
        Currency::find(&self.saved.currency).code
    }

    /// Saves another currency with the rate it already had. Returns whether it is saved now.
    pub(super) fn choose(&mut self, code: &str) -> bool {
        self.draft = Currency::find(code);
        self.input = self.saved_input();
        self.store();
        // After a failed save the field belongs to the earlier currency again.
        self.input = self.saved_input();
        self.saved.currency == code
    }

    /// Saves a rate whose field closed while it was being typed.
    pub(super) fn settle(&mut self) {
        let manual = self.saved.overrides.contains_key(self.draft.code);
        if manual && self.input.trim() != self.saved_input() {
            self.store();
            self.input = self.saved_input();
        }
    }

    fn saved_input(&self) -> String {
        let known = self.saved.overrides.get(self.draft.code);
        known.map_or_else(String::new, ToString::to_string)
    }

    /// Saves what is entered. The currency goes back to the saved one when that fails.
    fn store(&mut self) {
        self.message = self.save().unwrap_or_else(Some);
        self.draft = Currency::find(&self.saved.currency);
    }

    fn automatic(&self) -> bool {
        self.saved.currency != "USD" && !self.saved.overrides.contains_key(&self.saved.currency)
    }

    /// Returns what there is to say about a save that worked.
    fn save(&mut self) -> Result<Option<&'static str>, &'static str> {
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
        let mut saved_message = None;
        if self.unreadable {
            // The file may hold manual rates that never reached this window.
            let path = self.path.clone();
            match profile_json::recover(&path, |_| self.load()) {
                Ok(Some(())) => {
                    return Err("Loaded the saved currency settings. Check them and choose again.");
                }
                Ok(None) => {
                    self.unreadable = false;
                    saved_message = Some(
                        "Currency saved. The unreadable settings file was kept beside the new one.",
                    );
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
            self.feed = Some("Refreshing exchange rates…");
        } else {
            self.finish(Err(()));
        }
    }

    fn finish(&mut self, result: Result<RateCache, ()>) {
        self.pending = None;
        self.retry_at = Some(Instant::now() + RETRY_DELAY);
        self.feed = match result {
            Ok(cache)
                if self
                    .saved
                    .cache
                    .as_ref()
                    .is_some_and(|saved| saved.complete() && cache.date < saved.date) =>
            {
                Some("The feed returned older rates. Using the last downloaded rate.")
            }
            Ok(cache) => {
                self.saved.cache = Some(cache);
                (self.unreadable || profile_json::write(&self.path, &self.saved).is_err())
                    .then_some("Exchange rates refreshed. Could not save them for offline use.")
            }
            Err(()) => Some("Could not refresh exchange rates. Using the available rate."),
        };
    }

    fn refresh_while_usd(&self) -> bool {
        self.saved
            .refresh_while_usd
            .unwrap_or(self.saved.cache.is_some())
    }

    fn wanted(&self, billed: bool) -> bool {
        self.automatic() || billed || self.refresh_while_usd()
    }

    /// `billed`: a subscription or a top-up is recorded in another currency than dollars.
    pub(super) fn poll(&mut self, ctx: &Context, billed: bool) {
        if let Some(job) = &self.pending {
            match job.try_recv() {
                Ok(result) => self.finish(result),
                Err(TryRecvError::Disconnected) => self.finish(Err(())),
                Err(TryRecvError::Empty) => (),
            }
        }
        if self.pending.is_some() || !self.wanted(billed) {
            return;
        }
        let retry = self.retry_at.map_or(Duration::ZERO, |at| {
            at.saturating_duration_since(Instant::now())
        });
        let fresh = self
            .saved
            .cache
            .as_ref()
            .map_or(Duration::ZERO, |cache| cache.refresh_after(Utc::now()));
        let wait = retry.max(fresh);
        if wait.is_zero() {
            self.refresh(ctx);
        } else {
            ctx.request_repaint_after(wait);
        }
    }

    pub(super) fn ui(&mut self, ui: &mut Ui) {
        let mut chosen = self.draft;
        menu_with(ui, "Currency", self.draft.label, |ui| {
            for currency in CURRENCIES {
                let label = phrase(ui, currency.label);
                ui.selectable_value(&mut chosen, currency, label);
            }
        });
        if chosen != self.draft {
            self.choose(chosen.code);
        }
        let code = self.draft.code;
        if code == "USD" {
            let current = self.refresh_while_usd();
            let mut refresh = current;
            undo_switch(
                ui,
                "Refresh exchange rates while showing USD",
                &mut refresh,
                false,
            );
            if current != refresh {
                let previous = self.saved.refresh_while_usd.replace(refresh);
                if self.unreadable || profile_json::write(&self.path, &self.saved).is_err() {
                    self.saved.refresh_while_usd = previous;
                    self.message = Some("Could not save the currency settings.");
                } else {
                    self.message = None;
                }
            }
        }
        if code != "USD" {
            let was = self.saved.overrides.contains_key(code);
            let mut manual = was;
            let modes = [(false, "Auto"), (true, "Manual")];
            choices(ui, "Exchange rate", &mut manual, &modes);
            if manual != was {
                // A rate of one's own starts at the one in use.
                self.input = if manual {
                    self.display_for(code).rate.to_string()
                } else {
                    String::new()
                };
                self.store();
                self.input = self.saved_input();
            }
            if manual {
                ui.horizontal(|ui| {
                    note(ui, "1 USD =");
                    let name = fill(
                        ui,
                        "Manual exchange rate to {currency}",
                        &[("currency", &code)],
                    );
                    let field = text_edit(&mut self.input)
                        .desired_width(115.0)
                        .char_limit(32);
                    let field = ui.add(field);
                    let enabled = field.enabled();
                    field.widget_info(|| WidgetInfo::labeled(Role::TextInput, enabled, &name));
                    note(ui, code);
                    if field.lost_focus() && self.input.trim() != self.saved_input() {
                        self.store();
                    }
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    note(
                        ui,
                        self.display().source_label(desktop_locale::language(ui)),
                    );
                    if self.pending.is_none() {
                        let refresh = icon_button(ui, icons::REFRESH, phrase(ui, "Refresh rates"));
                        if refresh.clicked() {
                            self.refresh(ui.ctx());
                        }
                    }
                });
                if let Some(message) = self.feed {
                    note(ui, message);
                }
            }
        }
        if let Some(message) = self.message {
            note(ui, message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn a_usd_profile_only_reads_rates_in_the_background_when_needed_or_enabled() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(root.path());
        assert!(!settings.wanted(false));
        assert!(settings.wanted(true));
        settings.saved.refresh_while_usd = Some(true);
        profile_json::write(&settings.path, &settings.saved).unwrap();
        let reopened = Settings::open(root.path());
        assert!(reopened.wanted(false));
        assert_eq!(reopened.display().currency.code, "USD");

        settings.saved.cache = Some(RateCache {
            date: Utc::now().date_naive(),
            fetched_at: Utc::now(),
            rates: BTreeMap::new(),
        });
        settings.saved.refresh_while_usd = None;
        assert!(settings.wanted(false));
        settings.saved.refresh_while_usd = Some(false);
        profile_json::write(&settings.path, &settings.saved).unwrap();
        let reopened = Settings::open(root.path());
        assert!(!reopened.wanted(false));
        assert!(reopened.wanted(true));
    }

    fn view(code: &str, rate: f64) -> Display {
        Display {
            currency: Currency::find(code),
            rate,
            source: Source::Manual,
        }
    }

    #[test]
    fn matches_reference_rounding() {
        for (code, rate, usd, expected) in [
            ("USD", 1.0, 0.125, "$0.13"),
            ("EUR", 0.9, 3.0, "€2.70"),
            ("EUR", 1.0, 1.125, "€1.13"),
            ("EUR", 0.25, 3.0, "€0.75"),
            ("JPY", 155.5, 3.0, "JP¥467"),
            ("KRW", 1380.0, 0.0005, "₩1"),
            ("USD", 1.0, 1_234.5, "$1,234.50"),
            ("JPY", 158.0, 185.386, "JP¥29,291"),
            // Six decimals first, so these round up twice.
            ("USD", 1.0, 0.0049996, "$0.01"),
            ("USD", 1.0, 1.005, "$1.01"),
            ("JPY", 1.0, 0.4999996, "JP¥1"),
            ("USD", 1.0, 9.9999996, "$10.00"),
            ("USD", 1.0, 0.0049994, "$0.00"),
            ("JPY", 155.5, 0.003, "JP¥0"),
        ] {
            assert_eq!(view(code, rate).cost(usd, 400, 0), expected);
        }
        assert_eq!(view("EUR", 0.9).cost(0.0, 400, 400), "No pricing available");
        assert_eq!(view("EUR", 0.9).cost(0.0, 400, 0), "€0.00");
        for (code, rate, usd, expected) in [
            ("USD", 1.0, 0.0000494, Some("$0.000049")),
            ("USD", 1.0, 0.0000000012, Some("$0.0000000012")),
            ("JPY", 155.5, 0.003, Some("JP¥0.47")),
            ("USD", 1.0, 0.0049996, None),
            ("USD", 1.0, 0.0, None),
            ("JPY", 155.5, 3.0, None),
        ] {
            let hidden = view(code, rate).hidden_amount(Language::English, usd);
            assert_eq!(hidden.as_deref(), expected, "{code} {usd}");
        }
        let spanish = view("USD", 1.0).hidden_amount(Language::Spanish, 0.00001);
        assert_eq!(spanish.unwrap(), "$0,000010");
    }

    #[test]
    fn a_failed_save_leaves_the_rate_with_its_own_currency() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(root.path());
        for (code, rate) in [("JPY", "150"), ("EUR", "0.9")] {
            assert!(settings.choose(code));
            settings.input = rate.into();
            settings.store();
        }
        let file = settings.path.clone();
        settings.path = root.path().join("missing").join("display-currency.json");
        fs::write(root.path().join("missing"), "").unwrap();
        assert!(!settings.choose("JPY"));
        assert_eq!((settings.code(), &*settings.input), ("EUR", "0.9"));
        settings.path = file;
        settings.settle();
        assert_eq!(settings.saved.overrides["EUR"], 0.9);
        assert_eq!(settings.saved.overrides["JPY"], 150.0);
    }

    #[test]
    fn a_typed_rate_is_saved_when_its_field_closes() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(root.path());
        settings.choose("EUR");
        settings.input = "0.8".into();
        // The rate is automatic, so the field isn't there.
        settings.settle();
        assert!(settings.automatic());
        settings.store();
        settings.input = " 0.85 ".into();
        settings.settle();
        let rate = |settings: &Settings| settings.saved.overrides.get("EUR").copied();
        assert_eq!(rate(&Settings::open(root.path())), Some(0.85));
        // What isn't a rate leaves the saved one.
        settings.input = "abc".into();
        settings.settle();
        assert_eq!((rate(&settings), &*settings.input), (Some(0.85), "0.85"));
        // An empty field means the automatic rate, as in Javis.
        settings.input.clear();
        settings.settle();
        assert!(settings.automatic());
    }

    #[test]
    fn unreadable_settings_are_not_replaced_by_defaults() {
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

        let locked = crate::platform::testing::shut(&path);
        let mut settings = Settings::open(root.path());
        settings.draft = Currency::find("JPY");
        assert!(settings.save().is_err());
        drop(locked);
        settings.finish(downloaded());
        assert_eq!(fs::read(&path).unwrap(), saved);
        // The first save after the file is readable loads it for review.
        assert!(settings.save().is_err());
        assert_eq!(fs::read(&path).unwrap(), saved);
        assert_eq!(settings.display().cost(3.0, 400, 0), "€2.70");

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
        assert!(
            settings
                .saved
                .cache
                .as_ref()
                .unwrap()
                .refresh_after(Utc::now())
                .is_zero()
        );
        settings.draft = Currency::find("EUR");
        settings.input = "0.9".into();
        settings.save().unwrap();
        let mut settings = Settings::open(&root);
        assert_eq!(settings.display().cost(3.0, 400, 0), "€2.70");
        assert!(!settings.automatic());
        // Rates that were in use once stay up to date, also while dollars are shown.
        assert!(settings.wanted(false));
        let fresh = Settings::open(&root.join("new"));
        assert!(!fresh.wanted(false) && fresh.wanted(true));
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
        assert_eq!(settings.display().cost(3.0, 400, 0), "€2.25");
        assert_eq!(Settings::open(&root).display().cost(3.0, 400, 0), "€2.25");
        // Today's rates from a version without the lira are refreshed at once.
        let now = Utc::now();
        let cache = settings.saved.cache.as_mut().unwrap();
        let complete = cache.rates.clone();
        (cache.date, cache.fetched_at) = (now.date_naive(), now);
        assert_eq!(cache.refresh_after(now), REFRESH_INTERVAL);
        let cutoff = now + chrono::TimeDelta::hours(6);
        assert_eq!(
            cache.refresh_after(cutoff - chrono::TimeDelta::seconds(1)),
            Duration::from_secs(1)
        );
        assert!(cache.refresh_after(cutoff).is_zero());
        assert!(
            cache
                .refresh_after(now - chrono::TimeDelta::seconds(1))
                .is_zero()
        );
        cache.rates.remove("TRY");
        assert!(cache.refresh_after(now).is_zero());
        profile_json::write(&settings.path, &settings.saved).unwrap();
        let mut older = Settings::open(&root);
        assert_eq!(older.display().cost(3.0, 400, 0), "€2.25");
        assert_eq!(older.display_for("TRY").rate, 51.03);
        // The complete rates win even when the feed dates them a day earlier.
        older.finish(Ok(RateCache {
            date: yesterday.date_naive(),
            fetched_at: now,
            rates: complete,
        }));
        assert!(older.display_for("TRY").source == Source::Saved(yesterday.date_naive()));
        fs::remove_file(settings.path).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
