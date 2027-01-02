//! The limits of every enabled provider: the Limits page, and the rows Home and the
//! Dashboard share. Nothing here starts a request.

mod antigravity;
mod codex;
pub(super) mod compact;
mod history;
pub(super) mod list;
pub(super) mod plan;
pub(super) mod refresh;
mod switch;

use super::TrayApp;
use super::appearance::Palette;
use super::billing_services;
use super::codex_limits::account_switch::{Buttons, Cli};
use super::dashboard_window::{DeviceSource, DeviceState};
use super::home::{fading_line, text_column};
use super::hub_receiver::AccountIdentity;
use super::limit_providers::{CODEX, Entry, Place, Providers};
use super::limit_readings::{
    self, Credits, End, Foot, Kind, Provider, Quota, State, Status, Window, reading,
};
use super::limit_settings::{self, QuotaHistory};
use super::motion;
use super::reset_forecast;
use super::shared_limits::{Notice, own_key};
use super::subscriptions::Binding;
use super::tool_limits;
use super::tray::AccountMenu;
use crate::desktop_locale::{Language, fill, language, language_of, phrase};
use crate::desktop_look::marks::{self, Mark};
use crate::desktop_look::{Look, icons, paint};
use crate::desktop_plugins::QuotaReading;
use crate::desktop_ui::Compact;
use crate::hub::shared_settings::has_address;
use chrono::{DateTime, Local, TimeDelta, Utc};
use eframe::egui::{self, Align, Color32, FontId, Rect, Sense, Ui, vec2};
use plan::{Line, Plans};
use refresh::Refresh;
use std::cmp::Ordering;
use std::time::Duration;

type SwitchEnded = Option<Option<&'static str>>;

impl TrayApp {
    pub(super) fn limits_page(&mut self, ui: &mut Ui) {
        self.plugins.show_quota_alert(ui);
        self.reset_forecast.follow(ui.ctx());
        self.limit_settings.keep_history_windows(ui.ctx());
        self.settle_refreshes(ui.ctx());
        let frame = self.home_billing_frame();
        let computer = self.hub_receiver.computer();
        let notices: Vec<_> = self
            .shared_limits
            .notices()
            .into_iter()
            .filter(|notice| self.limit_providers.enabled(notice.provider))
            .collect();
        let switches = switch::Switches::new(self.switch_buttons());
        let mut billing = self.billing.lock().expect("Billing");
        let refresh = billing.with_data(&ui.ctx().clone(), frame, |data| {
            let plans = data.map(|data| plan::Plans { data, computer });
            let refreshes = &self.refreshes;
            let switches = Some(&switches);
            page(
                ui,
                &self.limit_accounts,
                Beside {
                    plans,
                    refreshes,
                    notices: &notices,
                    switches,
                },
            )
        });
        drop(billing);
        if let Some((cli, slot)) = switches.clicked.take() {
            self.switch_account(cli, slot, ui.ctx());
        }
        if let Some(index) = refresh {
            self.refresh_account(ui.ctx(), index);
        }
    }

    /// The accounts that Codex and the Antigravity CLI can be switched to.
    pub(super) fn switch_buttons(&self) -> Buttons {
        let codex = self.codex_limits.switch_buttons().into_iter();
        let codex = codex.map(|(slot, button)| (Cli::Codex, slot, button));
        let on = self.limit_providers.enabled("antigravity");
        let paused = |slot| !on || self.limit_providers.is_paused(slot);
        let agy = self.agy_accounts.buttons(paused).into_iter();
        let agy = agy.map(|(slot, button)| (Cli::Antigravity, slot, button));
        codex.chain(agy).collect()
    }

    /// The accounts of a CLI for the tray menu, and why the last switch failed once it has ended.
    pub(super) fn account_menu(&self, cli: Cli, ctx: &egui::Context) -> (AccountMenu, SwitchEnded) {
        match cli {
            Cli::Codex => (
                self.codex_limits.menu(ctx),
                self.codex_limits.switch_ended(),
            ),
            Cli::Antigravity => {
                let on = self.limit_providers.enabled("antigravity");
                let paused = |slot| self.limit_providers.is_paused(slot);
                let menu = on.then(|| self.agy_accounts.menu(ctx, paused));
                (menu.unwrap_or_default(), self.agy_accounts.switch_ended())
            }
        }
    }

    pub(super) fn switch_account(&mut self, cli: Cli, slot: u64, ctx: &egui::Context) {
        match cli {
            Cli::Codex => self.codex_limits.switch_account(slot, ctx),
            Cli::Antigravity => self.agy_accounts.switch(slot, ctx),
        }
    }

    /// Follows the accounts of the Antigravity CLI. An account that was added again isn't paused.
    pub(super) fn follow_agy_accounts(&mut self, ctx: &egui::Context, shown: bool) {
        let on = self.limit_providers.enabled("antigravity") && !self.benchmark;
        // Accounts can also be added and removed while the provider is off.
        if !self.agy_accounts.poll(ctx, on.then_some(shown)) {
            return;
        }
        if let Some(slot) = self.agy_accounts.take_fresh()
            && self.limit_providers.is_paused(slot)
        {
            let _ = self.limit_providers.set_paused(slot, false);
        }
        self.configure_limits();
        self.limit_checks.refresh(Some("antigravity"));
        ctx.request_repaint();
    }

    /// Checks every enabled provider again. Returns false when there is none.
    pub(super) fn check_all_limits(&mut self, ctx: &egui::Context) -> bool {
        self.limit_checks.refresh(None);
        let read = self.limit_readers().map(|limits| limits.refresh(ctx));
        read.contains(&true) || !self.limit_checks.states().is_empty()
    }

    /// Whether any provider could be read, once every check has ended.
    pub(super) fn limits_outcome(&mut self) -> Option<bool> {
        let checks = self.limit_checks.outcome()?;
        let [codex, claude] = self.limit_readers();
        Some(checks | codex.outcome()? | claude.outcome()?)
    }

    /// The accounts Home shows and how it shows them.
    pub(super) fn home_limits(&self, ctx: &egui::Context) -> (Vec<Account>, compact::Options) {
        let place = Place::Home;
        let accounts = in_order(&self.limit_accounts, &self.limit_providers, place);
        let accounts = accounts.filter(|own| self.limit_providers.on_home(own.entry().id));
        let ordered = self.limit_providers.is_ordered(place);
        (
            with_workbuddy_total(ctx, accounts.collect()),
            self.home_settings.limit_options(ordered),
        )
    }

    /// The accounts of the Dashboard, and whether it has an order of its own.
    pub(super) fn dashboard_limits(&self) -> (Vec<Account>, bool) {
        let place = Place::Dashboard;
        let accounts = in_order(&self.limit_accounts, &self.limit_providers, place);
        (accounts.collect(), self.limit_providers.is_ordered(place))
    }

    pub(super) fn scoped_dashboard_limits(&self, scope: &DeviceState) -> (Vec<Account>, bool) {
        let hosted = if scope.uses_hosted_hub() && scope.peers().next().is_some() {
            self.hub.as_ref().map(crate::hub::Hub::limits)
        } else {
            None
        };
        let limits = match scope.source() {
            Some(DeviceSource::Hosted) => hosted.as_ref(),
            Some(DeviceSource::Connected(source)) => self.hub_receiver.dashboard_limits(source),
            None => None,
        };
        let mut states = self.shared_limits.dashboard_states(scope, limits);
        self.limit_providers.trim_for_display(&mut states);
        let accounts = accounts(states, |slot, _| {
            let joined = || self.limit_providers.joined_with(slot?);
            let name = slot
                .and_then(|slot| self.limit_credentials.name(slot))
                .or_else(|| self.limit_credentials.name(joined()?))
                .or_else(|| self.codex_limits.profile_name(slot?));
            let order = slot.and_then(|slot| self.limit_providers.account_place(slot));
            (order.map(|rank| (0, rank)), name.map(Into::into))
        });
        let place = Place::Dashboard;
        let accounts = in_order(&accounts, &self.limit_providers, place);
        (accounts.collect(), self.limit_providers.is_ordered(place))
    }
}

/// The accounts in the order one list gives their providers.
fn in_order<'a>(
    accounts: &'a [Account],
    providers: &Providers,
    place: Place,
) -> impl Iterator<Item = Account> + use<'a> {
    let shown = providers.shown_in(place).into_iter();
    shown.flat_map(move |entry| {
        let own = accounts.iter().filter(|own| own.entry().id == entry.id);
        own.cloned()
    })
}

pub(super) use history::viewport as history_viewport;

/// One account of a provider with its last reading. A provider without a reading has one
/// row that says why.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Account {
    pub(super) provider: Provider,
    pub(super) status: Status,
    /// The saved account it belongs to.
    pub(super) slot: Option<u64>,
    /// The name from the paired Hub or from Settings.
    pub(super) name: Option<String>,
    /// What tells its name from a similar one while addresses are masked.
    pub(super) mark: Option<String>,
    /// Its place among the accounts of its provider, and how many there are.
    place: (usize, usize),
    /// Codex on this computer is signed in to it.
    signed_in: bool,
    pub(super) quota: Option<Quota>,
}

impl Account {
    pub(super) fn entry(&self) -> &'static Entry {
        self.provider.entry()
    }

    pub(super) fn details(&self) -> Option<&limit_readings::Account> {
        self.quota.as_ref()?.accounts.first()
    }

    /// The same number after a restart, which doesn't say whose account it is.
    fn id(&self) -> u64 {
        use sha2::{Digest, Sha256};
        let details = self.details();
        let key = details.and_then(|own| own.key.as_ref().map(|key| key.key.clone()));
        let key = key.or_else(|| details?.origin.as_ref()?.key.clone());
        let key = key.unwrap_or_else(|| format!("{:?}", self.slot));
        let hash = Sha256::digest(key.as_bytes());
        let (first, _) = hash.split_first_chunk().expect("a hash has 32 bytes");
        u64::from_be_bytes(*first)
    }

    fn owner(&self) -> limit_readings::Owner {
        limit_readings::Owner {
            id: self.id(),
            name: self.name.clone(),
            mark: self.mark.clone(),
            away: false,
        }
    }

    /// What tells it from the other accounts of its provider.
    pub(super) fn title(&self, ui: &Ui) -> String {
        let mask = limit_settings::masks_emails(ui.ctx());
        self.owner().label(language(ui), self.place.0, mask)
    }

    fn numbered(&self, language: Language) -> String {
        language.fill("Account {number}", &[("number", &(self.place.0 + 1))])
    }

    /// Its current session windows, for the quota alerts.
    /// `active` is the slot of the selected Codex profile. Notifications identify accounts by
    /// provider and number.
    pub(super) fn sessions(
        &self,
        ctx: &egui::Context,
        active: Option<u64>,
        now: DateTime<Utc>,
    ) -> Vec<QuotaReading> {
        let language = language_of(ctx);
        let mut name = String::from(language.phrase(self.entry().label));
        if self.goes_by_name() {
            name = format!("{name} · {}", self.numbered(language));
        }
        let details = self.details();
        let key = details.and_then(|account| Some(account.key.as_ref()?.key.clone()));
        let codex = key.is_some() && self.entry().id == CODEX && self.slot == active;
        let account = key.or_else(|| self.slot.map(|slot| slot.to_string()));
        let account = account.map(|account| own_key(&["alerts", self.entry().id, &account]));
        let quota = self.quota.iter().filter(|quota| !quota.stale);
        let windows = quota.flat_map(|quota| quota.windows.iter().map(move |own| (quota, own)));
        let line = |label: &str, window: &Window| {
            let mut text = format!("{label}: {}", reading(language, window, false));
            if let Some(reset) = window.reset {
                text = format!("{text} · {}", reset_text(language, window.end, reset, now));
            }
            text
        };
        let others = windows
            .clone()
            .filter(|(_, own)| own.kind != Kind::Session && own.used.is_some());
        let others = others.map(|(_, own)| line(language.phrase(&own.label), own));
        let others = others.collect::<Vec<_>>().join("\n");
        let sessions = windows.filter(|(_, window)| window.kind == Kind::Session);
        let sessions = sessions.filter_map(|(quota, window)| {
            let remaining = 100.0 - window.used?;
            Some(QuotaReading {
                window: own_key(&["alerts", self.provider.id(), &window.label]),
                account: account.clone(),
                name: name.clone(),
                text: line(language.phrase("Session"), window),
                others: others.clone(),
                checked: quota.checked,
                reset: window.reset,
                remaining,
                codex: codex && !window.extra && window.reset.is_some(),
            })
        });
        sessions.collect()
    }

    /// Whether its own name says more than its provider: one of several, or the only account
    /// behind the general name for third-party services.
    fn goes_by_name(&self) -> bool {
        self.place.1 > 1 || self.entry().id == "thirdparty" && self.name.is_some()
    }

    /// The name on Home and on the Dashboard.
    fn heading(&self, ui: &Ui, names: bool) -> String {
        let provider = phrase(ui, self.entry().label);
        match (self.goes_by_name(), names) {
            (false, _) => provider.into(),
            (true, false) => self.title(ui),
            (true, true) => format!("{provider} · {}", self.title(ui)),
        }
    }

    fn plan(&self) -> Option<&str> {
        let plan = self.details()?.plan.as_deref()?;
        // An address in place of a plan says nothing about the plan.
        (!has_address(plan)).then_some(plan)
    }

    /// What the page draws of it, for a benchmark. Its name is there also when no other
    /// account needs one.
    pub(super) fn rows(&self, ctx: &egui::Context) -> Vec<String> {
        let (language, now) = (language_of(ctx), Utc::now());
        let mut rows = Vec::new();
        let windows = self.windows();
        for window in &windows {
            let value = displayed_value(ctx, window, limit_settings::show_used(ctx), now);
            let title = window_title(language, self.provider, window, &windows);
            rows.extend([title, value]);
            rows.extend(
                window
                    .reset
                    .map(|reset| reset_text(language, window.end, reset, now)),
            );
        }
        rows.extend(resets(language, self.details(), now).map(|(count, _)| count));
        let name = self.name.as_ref();
        rows.extend(name.map(|name| limit_settings::account_label(ctx, name).into_owned()));
        rows
    }

    /// The windows and the balance beside them.
    fn windows(&self) -> Vec<Window> {
        let mut windows = self
            .quota
            .as_ref()
            .map_or(Vec::new(), |q| q.windows.clone());
        if self.provider.id() == "cline" {
            cline_month_detail(&mut windows);
        }
        if self.provider.id() == "typesafe" {
            let usage = windows
                .iter()
                .find_map(|window| window.typesafe_usage.clone());
            if let Some(balance) = windows.iter_mut().find(|window| {
                !window.spent
                    && window
                        .money
                        .as_ref()
                        .is_some_and(|(currency, _)| currency == "USD")
            }) {
                balance.typesafe_usage = usage;
            }
        }
        if self.entry().id == "openrouter" {
            // The balance stands above the limits of a key.
            windows.sort_by_key(|window| window.label != "Credits");
        }
        if let Some(credits) = self.details().and_then(|account| account.credits.clone()) {
            windows.push(Window::named(
                "Credits".into(),
                None,
                None,
                Some(limit_readings::credits_text(&credits)),
                None,
            ));
        }
        windows
    }
}

fn cline_month_detail(windows: &mut Vec<Window>) {
    let monthly_spend = windows.iter().position(|window| {
        window.spent
            && window.label == "Usage credits"
            && window
                .money
                .as_ref()
                .is_some_and(|(currency, _)| currency == "USD")
    });
    let Some(spend) = monthly_spend else { return };
    if let Some(balance) = windows
        .iter()
        .position(|window| window.credit_balance.is_some())
    {
        let amount = windows[spend].value(Language::English, false);
        let detail = limit_readings::LocalDetail::Text("Month spent", amount);
        windows[balance].local_details = Some([detail].as_slice().into());
        windows.remove(spend);
    } else {
        windows[spend].label = "Month spent".into();
    }
}

/// The accounts behind the states, in their order. `identify` gives the place an account
/// has here or on the paired Hub and its name.
type Order = (Option<(u8, usize)>, Option<String>);

pub(super) fn accounts(
    states: Vec<State>,
    identify: impl Fn(Option<u64>, Option<&AccountIdentity>) -> Order,
) -> Vec<Account> {
    ordered_accounts(states, |slot, key| (identify(slot, key), None))
}

pub(super) fn ordered_accounts(
    states: Vec<State>,
    identify: impl Fn(Option<u64>, Option<&AccountIdentity>) -> (Order, Option<usize>),
) -> Vec<Account> {
    let mut accounts = Vec::new();
    for state in states {
        let quotas: Vec<_> = match &state.quota {
            Some(quota) => quota.by_account().map(Some).collect(),
            None => vec![None],
        };
        for quota in quotas {
            let key = quota.as_ref().and_then(|quota| quota.accounts.first());
            let ((rank, name), shared) =
                identify(state.account, key.and_then(|account| account.key.as_ref()));
            let origin = key.and_then(|account| account.origin.as_ref());
            let name = name.or_else(|| origin?.name.clone());
            let name = name.or_else(|| key?.name.clone());
            let account = Account {
                provider: state.provider,
                status: state.status,
                slot: state.account,
                name,
                mark: None,
                place: (0, 1),
                signed_in: state.signed_in,
                quota,
            };
            accounts.push((rank.unwrap_or((u8::MAX, 0)), shared, account));
        }
    }
    let same = |a: &(_, _, Account), b: &(_, _, Account)| a.2.entry().id == b.2.entry().id;
    for own in accounts.chunk_by_mut(same) {
        own.sort_by_key(|(rank, _, _)| *rank);
        // Apply the Hub's order in the slots of verified accounts. An unverified account
        // keeps the position chosen on this computer and never supplies a shared rank.
        let mut shared: Vec<_> = own
            .iter()
            .filter_map(|(_, rank, account)| Some(((*rank)?, account.clone())))
            .collect();
        if shared.len() > 1 {
            shared.sort_by_key(|(rank, _)| *rank);
            for ((_, _, row), (_, ordered)) in own
                .iter_mut()
                .filter(|(_, rank, _)| rank.is_some())
                .zip(shared)
            {
                *row = ordered;
            }
        }
        let count = own.len();
        // Two checks of one provider, such as a key and an account, have names of their own.
        let mixed = own
            .iter()
            .any(|(_, _, account)| account.provider != own[0].2.provider);
        for (index, (_, _, account)) in own.iter_mut().enumerate() {
            account.place = (index, count);
            if mixed && account.name.is_none() {
                account.name = Some(account.provider.label().into());
            }
        }
        let names: Vec<_> = own.iter().map(|own| own.2.name.clone()).collect();
        for (_, _, account) in own {
            let id = account.id();
            let Some(name) = &mut account.name else {
                continue;
            };
            let names = || names.iter().flatten().map(String::as_str);
            if !limit_settings::look_alike(name, names()) {
                continue;
            }
            let twice = names().filter(|own| own.eq_ignore_ascii_case(name)).nth(1);
            let mark = account.slot.unwrap_or(id);
            let mark = limit_settings::account_mark(mark);
            // One address can have several workspaces, which look the same without a mask too.
            match twice {
                Some(_) => *name = format!("{name} · {mark}"),
                None => account.mark = Some(mark),
            }
        }
    }
    accounts
        .into_iter()
        .map(|(_, _, account)| account)
        .collect()
}

/// One reading for all accounts of WorkBuddy, when each of them has a current one of the same
/// kind. Otherwise the sum would be wrong or leave an account out.
fn workbuddy_total(own: &[Account]) -> Option<Account> {
    let [first, _, ..] = own else {
        return None;
    };
    let windows = &first.quota.as_ref()?.windows;
    if windows.is_empty() {
        return None;
    }
    let mut sums = vec![Credits::default(); windows.len()];
    let mut keys = std::collections::BTreeSet::new();
    for account in own {
        let details = account.details()?;
        let origin = details
            .origin
            .as_ref()
            .and_then(|origin| origin.key.clone());
        let key = details.key.as_ref().map(|key| key.key.clone()).or(origin)?;
        let own_windows = &account.quota.as_ref()?.windows;
        if account.provider != first.provider
            || is_stale(account)
            || own_windows.len() != windows.len()
            || !keys.insert(key)
        {
            return None;
        }
        let mut matched = vec![false; windows.len()];
        for one in own_windows {
            let credits = one.credits?;
            let fits = |amount: f64| (0.0..=credits.limit).contains(&amount);
            let index = windows.iter().position(|other| {
                one.label == other.label
                    && one.kind == other.kind
                    && one.reset == other.reset
                    && one.end == other.end
                    && one.length == other.length
                    && one.minutes == other.minutes
            })?;
            if matched[index]
                || !credits.limit.is_finite()
                || credits.limit <= 0.0
                || !fits(credits.used)
                || !fits(credits.left)
            {
                return None;
            }
            matched[index] = true;
            let sum = &mut sums[index];
            sum.used += credits.used;
            sum.limit += credits.limit;
            sum.left += credits.left;
        }
    }
    let combined: Vec<_> = windows
        .iter()
        .cloned()
        .zip(sums)
        .map(|(mut window, sum)| {
            if ![sum.used, sum.limit, sum.left]
                .into_iter()
                .all(f64::is_finite)
            {
                return None;
            }
            window.used = Some(sum.used / sum.limit * 100.0);
            let [used, limit, left] = [sum.used, sum.limit, sum.left].map(|amount| {
                if amount >= 1e21 {
                    format!("{amount:e}")
                } else {
                    tool_limits::credits(amount).to_string()
                }
            });
            window.detail = Some(format!("{used} of {limit} credits used · {left} remaining"));
            if windows.len() == 1 {
                window.label = "Total credits".into();
                window.shown = None;
            }
            window.credits = Some(sum);
            Some(window)
        })
        .collect::<Option<_>>()?;
    let quotas = || own.iter().filter_map(|account| account.quota.as_ref());
    let mut quota = quotas().min_by_key(|quota| quota.expires())?.clone();
    quota.checked = quotas().map(|quota| quota.checked).min()?;
    quota.history = Default::default();
    quota.windows = combined;
    quota.accounts.clear();
    Some(Account {
        name: None,
        slot: None,
        place: (0, 1),
        quota: Some(quota),
        ..first.clone()
    })
}

/// The accounts of WorkBuddy as one, when that option is on and they fit together.
fn with_workbuddy_total(ctx: &egui::Context, accounts: Vec<Account>) -> Vec<Account> {
    if !limit_settings::workbuddy_total(ctx) {
        return accounts;
    }
    let own = |account: &Account| account.entry().id == "workbuddy";
    let Some(place) = accounts.iter().position(own) else {
        return accounts;
    };
    let selected: Vec<_> = accounts
        .iter()
        .filter(|account| own(account))
        .cloned()
        .collect();
    let Some(total) = workbuddy_total(&selected) else {
        return accounts;
    };
    let mut accounts = accounts;
    accounts.retain(|account| !own(account));
    accounts.insert(place, total);
    accounts
}

/// The accounts a subscription can be bound to. One that nothing tells from the others is left out.
/// Other devices see the binding, so a typed name isn't in it.
pub(super) fn billing_accounts(
    accounts: &[Account],
    computer: &str,
) -> Vec<billing_services::Account> {
    let accounts = accounts.iter();
    let named = accounts.filter_map(|account| billing_account(account, computer));
    named.collect()
}

fn billing_account(account: &Account, computer: &str) -> Option<billing_services::Account> {
    if account.quota.is_none() && account.slot.is_none() {
        return None;
    }
    let windows = account.quota.iter().flat_map(|quota| &quota.windows);
    let left = windows.clone().filter(|window| !window.spent);
    let left = left.filter_map(|window| {
        let (code, amount) = window.money.clone()?;
        super::currency::price_digits(&code)?;
        // What was bought comes before a part of the plan that starts again.
        let again = window.reset.is_some() && window.end != End::Expiry;
        Some((again, (code, amount.parse().ok()?)))
    });
    let balance = left.min_by_key(|(again, _)| *again);
    let details = account.details();
    let origin = details.and_then(|details| details.origin.as_ref()?.key.clone());
    let given = details.and_then(|details| Some(details.key.as_ref()?.key.clone()));
    let service = account.entry().id;
    // The profiles of Codex are counted. The number of any other account is random.
    let counted = service == super::limit_providers::CODEX;
    let owner = if counted { computer } else { "" };
    let own = account.slot.map(|slot| {
        super::shared_limits::own_key(&["subscription", service, owner, &slot.to_string()])
    });
    let own = own.unwrap_or_default();
    let key = given.or(origin).unwrap_or_else(|| own.clone());
    let label = account.provider.label();
    let fixed = key.is_empty() && account.name.as_deref() == Some(label);
    let profile = if fixed { label.into() } else { String::new() };
    if key.is_empty() && !fixed && account.place.1 > 1 {
        return None;
    }
    Some(billing_services::Account {
        service: service.into(),
        binding: Binding {
            account_key: key,
            profile_name: profile,
            ..Binding::default()
        },
        shown: account.name.clone(),
        mark: account.mark.clone(),
        plan: account.plan().map(str::to_owned),
        own,
        only_money: balance.is_some() && windows.clone().all(|window| window.money.is_some()),
        balance: balance.map(|(_, balance)| balance),
    })
}

/// The readings of the accounts for the surfaces outside the window, which can show one of them.
pub(super) fn owned(accounts: &[Account]) -> impl Iterator<Item = Quota> {
    accounts.iter().filter_map(|account| {
        let mut quota = account.quota.clone()?;
        let other = |other: &Account| other.provider == account.provider && other.signed_in;
        quota.owner = account.owner();
        quota.owner.away = !account.signed_in && accounts.iter().any(other);
        Some(quota)
    })
}

/// The slot of the account that a reading of [`owned`] is of, and whether Codex on this
/// computer is signed in to it.
pub(super) fn whose(accounts: &[Account], quota: &Quota) -> Option<(Option<u64>, bool)> {
    let own = |own: &&Account| own.provider == quota.provider && own.id() == quota.owner.id;
    let own = accounts.iter().find(own)?;
    Some((own.slot, own.signed_in))
}

/// The text beside a provider without a current reading.
pub(super) fn status_text(status: Status) -> &'static str {
    match status {
        Status::Ready | Status::Idle | Status::Pending => "",
        Status::NotSetUp => "Not signed in",
        Status::SignedOut | Status::Rejected => "Sign in again",
        Status::ClineSignedOut => "Open Cline",
        Status::AppSessionEncrypted => "Encrypted by app",
        Status::RateLimited => "Usage API limited",
        Status::Unavailable => "Unavailable",
        Status::Locked => "Keyring locked",
    }
}

pub(super) fn countdown(remaining: TimeDelta) -> String {
    let minutes = remaining.num_milliseconds().saturating_add(30_000) / 60_000;
    if minutes >= 1440 {
        format!("{}d {}h", minutes / 1440, minutes % 1440 / 60)
    } else if minutes >= 60 {
        format!("{}h {}m", minutes / 60, minutes % 60)
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        "<1m".into()
    }
}

/// When `countdown` shows something else. egui wakes a little early, so this waits longer.
fn next_countdown(remaining: TimeDelta) -> Duration {
    let millis = remaining.num_milliseconds().saturating_add(30_000).max(0) as u64;
    let step = if millis >= 86_400_000 {
        3_600_000
    } else {
        60_000
    };
    Duration::from_millis(millis % step + 100)
}

/// Draws the countdowns again within a minute, while something shows them.
fn follow_the_clock(ui: &Ui, accounts: &[Account]) {
    if accounts.iter().any(|account| account.quota.is_some()) {
        ui.ctx().request_repaint_after(Duration::from_secs(60));
    }
}

/// Text in the size the desktop app gives in pixels, with the chosen text size.
fn font(ui: &Ui, size: f32) -> FontId {
    let mut font = egui::TextStyle::Small.resolve(ui.style());
    font.size *= size / 9.75;
    font
}

fn line(ui: &mut Ui, height: f32) -> Rect {
    let scale = egui::TextStyle::Small.resolve(ui.style()).size / 9.75;
    let size = vec2(ui.available_width(), height * scale.max(1.0));
    ui.allocate_exact_size(size, Sense::hover()).0
}

/// The check mark behind the name of the account Codex on this computer is signed in to.
fn signed_in(ui: &Ui, title: Rect, account: &Account) {
    let center = egui::pos2(title.right() + 9.0, title.center().y);
    let mark = Rect::from_center_size(center, vec2(8.0, 8.0));
    paint(ui.painter(), icons::CHECK, mark, Look::of(ui).accent);
    let id = ui.scope_id().with(("signed-in", account.place));
    let area = ui.interact(mark.expand(3.0), id, Sense::hover());
    let hint = phrase(ui, "Local");
    let label = format!("{} · {hint}", account.title(ui));
    area.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &label));
    area.on_hover_text(hint);
}

/// Text at both ends of a line. The right one keeps at most 42 % of it.
fn ends(ui: &mut Ui, rect: Rect, indent: f32, texts: [(&str, &FontId, Color32); 2]) {
    ends_with_room(ui, rect, indent, 0.0, texts);
}

/// The same with room for a mark behind the left text. Returns the place of that text.
fn ends_with_room(
    ui: &mut Ui,
    rect: Rect,
    indent: f32,
    room: f32,
    [left, right]: [(&str, &FontId, Color32); 2],
) -> Rect {
    let galley = ui
        .painter()
        .layout_no_wrap(right.0.to_owned(), right.1.clone(), right.2);
    let width = galley.size().x.min(rect.width() * 0.6);
    let split = rect.right() - width;
    let end = if width > 0.0 { split - 8.0 } else { split } - room;
    let from = rect.left() + indent;
    let end = end.max(from);
    text_column(ui, rect, from..end, left.0, left.1, left.2, Align::Min);
    if width > 0.0 {
        // A smaller text beside a name sits at the top of its line.
        let lift = if right.1.size < left.1.size { 2.0 } else { 0.0 };
        text_column(
            ui,
            rect.translate(vec2(0.0, -lift)),
            split..rect.right(),
            right.0,
            right.1,
            right.2,
            Align::Max,
        );
    }
    let text = ui
        .painter()
        .layout_no_wrap(left.0.to_owned(), left.1.clone(), left.2);
    rect.with_min_x(from)
        .with_max_x(end.min(from + text.size().x))
}

/// What the page shows of an account beside its reading.
#[derive(Clone, Copy, Default)]
pub(super) struct Beside<'a> {
    plans: Option<Plans<'a>>,
    refreshes: &'a [Refresh],
    notices: &'a [&'a Notice],
    switches: Option<&'a switch::Switches>,
}

/// The Limits page. Returns the place of the account to check again.
pub(super) fn page(ui: &mut Ui, accounts: &[Account], beside: Beside<'_>) -> Option<usize> {
    if accounts.is_empty() && beside.notices.is_empty() {
        crate::desktop_look::rows::note(ui, "Turn on a provider under AI Tool Limits in Settings.");
        return None;
    }
    let mut refresh = None;
    super::page_scroll()
        .id_salt("limits")
        .content_margin(super::PAGE_MARGIN)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let same = |a: &Account, b: &Account| a.entry().id == b.entry().id;
            let mut before = 0;
            for (index, own) in accounts.chunk_by(same).enumerate() {
                let id = own[0].entry().id;
                let block = ui.push_id(id, |ui| {
                    ui.add_space(if index == 0 { -1.0 } else { 12.0 });
                    let again = provider(ui, own, beside);
                    for notice in beside.notices.iter().filter(|notice| notice.provider == id) {
                        device_notice(ui, notice);
                    }
                    if id == CODEX {
                        reset_forecast::ui(ui, [&font(ui, 11.0), &font(ui, 9.0)]);
                    }
                    ui.add_space(12.5);
                    again
                });
                let look = Look::of(ui);
                let rect = block.response.rect;
                let rule = egui::Stroke::new(1.0, look.line(0.08));
                ui.painter().hline(rect.x_range(), rect.bottom(), rule);
                refresh = refresh.or(block.inner.map(|own| before + own));
                before += own.len();
            }
            for notice in beside.notices.iter().filter(|notice| {
                accounts
                    .iter()
                    .all(|account| account.entry().id != notice.provider)
            }) {
                if let Some(entry) = super::limit_providers::find(notice.provider) {
                    ui.label(crate::desktop_look::bold(ui, phrase(ui, entry.label)));
                }
                device_notice(ui, notice);
            }
        });
    follow_the_clock(ui, accounts);
    refresh
}

fn device_notice(ui: &mut Ui, notice: &Notice) {
    let action = phrase(ui, notice.text);
    let device = notice
        .device
        .as_deref()
        .unwrap_or_else(|| phrase(ui, "Paired device"));
    let device = limit_settings::account_label(ui.ctx(), device);
    crate::desktop_look::rows::note(ui, format!("{device} · {action}"));
}

/// One provider. Returns the place of the account to check again.
fn provider(ui: &mut Ui, own: &[Account], beside: Beside<'_>) -> Option<usize> {
    let look = Look::of(ui);
    let first = &own[0];
    let entry = first.entry();
    let (name, meta) = (font(ui, 12.0), font(ui, 10.0));
    let several = own.len() > 1;
    let right = if several {
        fill(ui, "{count} accounts", &[("count", &own.len())])
    } else {
        note_of(ui, first)
    };
    let head = line(ui, 16.0);
    let icon = egui::Align2::LEFT_CENTER.align_size_within_rect(vec2(12.0, 12.0), head);
    let logo = |ui: &Ui, id, rect: Rect, color| {
        marks::paint(ui, Mark::Limit(id), rect.center(), 12.0, color);
    };
    // Third-party accounts of different services have their own logos below.
    let service = first.provider.logo();
    let mixed = own.iter().any(|account| account.provider.logo() != service);
    let color = if several {
        look.text
    } else {
        name_color(ui, first)
    };
    logo(ui, if mixed { entry.id } else { service }, icon, color);
    let title = if several || !first.goes_by_name() {
        phrase(ui, entry.label).into()
    } else {
        first.title(ui)
    };
    let title = (title.as_str(), &name, color);
    ends(ui, head, 20.0, [title, (&right, &meta, look.muted)]);
    if let Some(plans) = beside.plans {
        let at = if several { Line::Provider } else { Line::Alone };
        plans.attach(ui, head, own, at);
    }
    if first.status == Status::Pending && first.quota.is_none() {
        ghost(ui);
    }
    if entry.id == "workbuddy"
        && limit_settings::workbuddy_total(ui.ctx())
        && let Some(total) = workbuddy_total(own)
    {
        ui.add_space(8.5);
        ui.push_id("total", |ui| windows(ui, &total, 10.0));
        ui.add_space(8.0);
    }
    let mut again = None;
    for (index, account) in own.iter().enumerate() {
        let (mut area, mut place) = (head, None);
        if several {
            if index > 0 {
                let gap = line(ui, 20.0);
                fading_line(ui, gap.x_range(), gap.center().y);
            } else {
                ui.add_space(8.0);
            }
            let rect = line(ui, 14.0);
            area = rect;
            let title = account.title(ui);
            let right = note_of(ui, account);
            let color = name_color(ui, account);
            let left = (title.as_str(), &font(ui, 11.0), color);
            let mut indent = 0.0;
            if mixed {
                let icon = Rect::from_min_size(rect.min, vec2(12.0, rect.height()));
                logo(ui, account.provider.logo(), icon, color);
                indent = 20.0;
            }
            let room = if account.signed_in { 14.0 } else { 0.0 };
            let texts = [left, (&right, &meta, look.muted)];
            let title = ends_with_room(ui, rect, indent, room, texts);
            if let Some(plans) = beside.plans {
                plans.attach(ui, rect, std::slice::from_ref(account), Line::Member);
            }
            if account.signed_in {
                signed_in(ui, title, account);
            } else if let Some(switches) = beside.switches {
                switches.ui(ui, account, title);
            }
            let center = title.right_center() + vec2(12.0, 0.0);
            place = Some(Rect::from_center_size(center, vec2(10.0, 10.0)));
        }
        if let Some(quota) = &account.quota {
            place = Some(updated(ui, account, quota, &meta));
            ui.add_space(8.5);
            ui.push_id(("meters", account.place), |ui| {
                windows(ui, account, if several { 8.0 } else { 10.0 });
            });
        }
        let now = Utc::now();
        if let Some((count, expiry)) = resets(language(ui), account.details(), now) {
            ui.add_space(8.0);
            let rect = line(ui, 12.0);
            let small = font(ui, 9.0);
            let texts = [&count, &expiry].map(|text| (text.as_str(), &small, look.muted));
            let dates = reset_dates(language(ui), account.details(), now);
            let mark = if dates.is_empty() { 0.0 } else { 14.0 };
            ends(ui, rect.with_max_x(rect.right() - mark), 0.0, texts);
            if mark > 0.0 {
                let center = rect.right_center() - vec2(5.0, 0.0);
                let icon = Rect::from_center_size(center, vec2(10.0, 10.0));
                icons::paint(
                    ui.painter(),
                    icons::INFO,
                    icon,
                    look.muted.gamma_multiply(0.6),
                );
            }
            let id = ui.scope_id().with(("resets", index));
            let line = ui.interact(rect, id, Sense::hover());
            line.widget_info(|| {
                let text = format!("{count} {dates}");
                egui::WidgetInfo::labeled(egui::Role::Label, true, text.trim_end())
            });
            if !dates.is_empty() {
                line.on_hover_text(dates);
            }
        }
        // Another computer has to ask for its own accounts.
        let origin = account.details().and_then(|own| own.origin.as_ref());
        if origin.is_some_and(|origin| origin.device.is_some()) {
            continue;
        }
        // An account without a reading can be checked again too.
        let place =
            place.unwrap_or_else(|| Rect::from_min_size(line(ui, 12.0).min, vec2(10.0, 10.0)));
        let hovered = ui.rect_contains_pointer(area.with_max_y(ui.min_rect().bottom()));
        let mark = refresh::mark(beside.refreshes, account);
        if refresh::button(ui, account, place, hovered, mark) {
            again = Some(index);
        }
    }
    again
}

/// How many resets an account has saved, and how long the first of them last.
pub(super) fn resets(
    language: Language,
    account: Option<&limit_readings::Account>,
    now: DateTime<Utc>,
) -> Option<(String, String)> {
    let count = account?.reset_credits.filter(|&count| count > 0)?;
    let text = if count == 1 {
        "{count} reset"
    } else {
        "{count} resets"
    };
    let mut ends: Vec<_> = coming(account, now)
        .map(|end| countdown(end - now))
        .collect();
    let more = ends.len().saturating_sub(3);
    ends.truncate(3);
    ends.extend((more > 0).then(|| format!("+{more}")));
    Some((language.fill(text, &[("count", &count)]), ends.join(" · ")))
}

/// The day and time each saved reset expires, one to a line.
fn reset_dates(
    language: Language,
    account: Option<&limit_readings::Account>,
    now: DateTime<Utc>,
) -> String {
    let dates = coming(account, now).map(|end| {
        let at = end.with_timezone(&Local);
        let left = countdown(end - now);
        let left = language.fill("Expires {value}", &[("value", &left)]);
        format!("{} · {left}", language.numeric_moment(at, false))
    });
    dates.collect::<Vec<_>>().join("\n")
}

fn coming(
    account: Option<&limit_readings::Account>,
    now: DateTime<Utc>,
) -> impl Iterator<Item = DateTime<Utc>> {
    let ends = account.into_iter().flat_map(|account| &account.reset_ends);
    ends.copied().filter(move |end| *end > now)
}

/// The plan of an account, or why it has no reading.
fn note_of(ui: &Ui, account: &Account) -> String {
    match account.plan() {
        Some(plan) => plan.into(),
        None if account.quota.is_none() => phrase(ui, account_status_text(account)).into(),
        None if account.status == Status::Ready => {
            phrase(ui, adapter_label(account.provider)).into()
        }
        None => String::new(),
    }
}

fn adapter_label(provider: Provider) -> &'static str {
    match provider.id() {
        "newapi-account" => "New API · Account",
        "newapi-key" => "New API · API key",
        "sub2api" => "Sub2API · Account",
        "custom-balance" => "Custom",
        _ => "",
    }
}

fn limit_color(ui: &Ui, provider: Provider) -> Color32 {
    match provider.id() {
        "newapi-account" | "newapi-key" => super::theme::hex(0xc738fb),
        "sub2api" => super::theme::hex(0x39d9e7),
        "custom-balance" => super::theme::hex(0x8a96a8),
        _ => provider.color(Palette::workspace(ui)),
    }
}

fn account_status_text(account: &Account) -> &'static str {
    tool_limits::credential_action(account.provider.id(), account.status)
        .unwrap_or_else(|| status_text(account.status))
}

/// Whether the reading of an account is no longer current.
fn is_stale(account: &Account) -> bool {
    account
        .quota
        .as_ref()
        .is_some_and(|quota| account.status != Status::Ready || Utc::now() >= quota.expires())
}

/// A name steps back with its old reading. The name above several accounts stays.
fn name_color(ui: &Ui, account: &Account) -> Color32 {
    let look = Look::of(ui);
    if is_stale(account) {
        look.muted
    } else {
        look.text
    }
}

/// When the reading was taken. Returns the place for the refresh button after it.
fn updated(ui: &mut Ui, account: &Account, quota: &Quota, font: &FontId) -> Rect {
    let now = Utc::now();
    let time = language(ui).age(quota.checked, now);
    let stale = is_stale(account);
    let mut text = if stale {
        format!("{} · {time}", phrase(ui, "Stale"))
    } else {
        fill(ui, "Updated {time}", &[("time", &time)])
    };
    if account.provider.id() == tool_limits::OPENCODE_LOCAL && !stale {
        // An estimate always says so.
        text.push_str(" · ");
        text.push_str(phrase(ui, account.provider.source()));
    } else if limit_settings::show_source(ui.ctx()) {
        let origin = account
            .details()
            .and_then(|account| account.origin.as_ref());
        let own = match account.provider {
            // Its own program answers, whatever the way to ask it is called.
            Provider::CODEX => "CLI",
            provider => provider.source(),
        };
        // An old reading only says which device it is from.
        let source = origin
            .map_or(Some(own), |origin| origin.source)
            .filter(|_| !stale);
        let device = origin.and_then(|origin| origin.device.as_deref());
        for part in source
            .map(|name| phrase(ui, name))
            .into_iter()
            .chain(device)
        {
            text.push_str(" · ");
            text.push_str(part);
        }
    }
    let color = Look::of(ui).muted;
    let rect = line(ui, 13.0);
    let galley = ui
        .painter()
        .layout_no_wrap(text.clone(), font.clone(), color);
    let end = rect.left() + galley.size().x;
    let problem = account_status_text(account);
    text_column(
        ui,
        rect,
        rect.left()..rect.right(),
        &text,
        font,
        color,
        Align::Min,
    );
    if stale && !problem.is_empty() {
        let hint = ui.interact(
            rect,
            ui.scope_id().with(("stale", account.place)),
            Sense::hover(),
        );
        hint.on_hover_text(phrase(ui, problem));
    }
    Rect::from_center_size(egui::pos2(end + 9.0, rect.center().y), vec2(10.0, 10.0))
}

fn window_title(
    language: Language,
    provider: Provider,
    window: &Window,
    windows: &[Window],
) -> String {
    if provider == Provider::CODEX
        && let Some(title) = codex::additional_title(language, window, windows)
    {
        return title;
    }
    window.title(language, false)
}

/// The meters, two on a line. A balance and the odd one at the end take the whole width.
fn windows(ui: &mut Ui, account: &Account, gap: f32) {
    let colors = [limit_color(ui, account.provider), name_color(ui, account)];
    let mut windows = account.windows();
    balances_last(account.entry().id, &mut windows);
    // What was spent has a row of its own at the end.
    let spends = windows.iter().filter_map(|window| window.spend.as_ref());
    let notes: Vec<_> = spends
        .filter_map(|spend| spend.note(language(ui)))
        .collect();
    windows.extend(notes);
    let top = ui.cursor().min;
    let area = Rect::from_min_size(top, vec2(ui.available_width(), 0.0));
    let info = if account.provider.id() == "antigravity" {
        if let Some(groups) = antigravity::headings(&windows) {
            let mut info = Vec::new();
            for (index, group) in groups.iter().enumerate() {
                if index != 0 {
                    ui.add_space(10.0);
                }
                let heading = line(ui, 16.0);
                let style = font(ui, 11.0);
                let look = Look::of(ui);
                ends(
                    ui,
                    heading,
                    0.0,
                    [(group.name, &style, look.text), ("", &style, look.muted)],
                );
                info.extend(window_rows(
                    ui,
                    group.windows.iter().copied(),
                    gap,
                    colors,
                    true,
                    |_| false,
                    None,
                ));
            }
            info
        } else {
            window_rows(
                ui,
                antigravity::legacy_weekly(&windows),
                gap,
                colors,
                false,
                |_| true,
                None,
            )
        }
    } else {
        let codex = (account.provider == Provider::CODEX).then_some(windows.as_slice());
        let id = account.entry().id;
        let alone = |window: &Window| takes_a_line(id, window);
        window_rows(ui, &windows, gap, colors, false, alone, codex)
    };
    let area = area.with_max_y(ui.min_rect().bottom());
    history::attach(ui, area, account, &windows, colors[0]);
    // The detail buttons sit above the history click target for the account.
    for (rect, window, details) in info {
        detail_button(ui, rect, window, details);
    }
}

/// These say what is left of a balance without a bar, below the windows with one.
fn balances_last(provider: &str, windows: &mut [Window]) {
    if !["claude", "codex", "factory", "opencode"].contains(&provider) {
        return;
    }
    for window in windows.iter_mut() {
        let balance = window.kind == Kind::Billing || window.money.is_some();
        window.note_only |= window.used.is_none() && (balance || window.label == "Credits");
    }
    windows.sort_by_key(|window| window.note_only);
}

/// Whether a window has a line of its own, as in Token Monitor. The others stand two on a line.
fn takes_a_line(provider: &str, window: &Window) -> bool {
    const LINES: [&str; 10] = [
        "copilot",
        "cursor",
        "grok",
        "kiro",
        "mimo",
        "openrouter",
        "qoder",
        "thirdparty",
        "workbuddy",
        "zed",
    ];
    let pairs = ["hark", "hermes", "manus", "notion", "vercel", "volcengine"];
    LINES.contains(&provider)
        || window.note_only
        || window.kind == Kind::Billing && !pairs.contains(&provider)
}

type DetailTarget<'a> = (Rect, &'a Window, &'a [limit_readings::LocalDetail]);

fn window_rows<'a>(
    ui: &mut Ui,
    windows: impl IntoIterator<Item = &'a Window>,
    gap: f32,
    colors: [Color32; 2],
    grouped: bool,
    alone: impl Fn(&Window) -> bool,
    codex: Option<&[Window]>,
) -> Vec<DetailTarget<'a>> {
    let mut windows = windows.into_iter().peekable();
    let mut space = 0.0;
    let mut info = Vec::new();
    while let Some(window) = windows.next() {
        let fits = |window: &Window| {
            (grouped || window.used.is_some())
                && !(codex.is_some() && window.extra)
                && !alone(window)
        };
        let next = if fits(window) {
            windows.next_if(|next| fits(next))
        } else {
            None
        };
        let row = std::iter::once(window).chain(next);
        ui.add_space(space);
        let resets = window.reset.is_some() || next.is_some_and(|next| next.reset.is_some());
        let height = match resets {
            true => 41.0,
            // A row without a bar.
            false if !window.shows_meter() => 14.0,
            false => 25.0,
        };
        // A line of text brings some space of its own.
        space = if height == 25.0 { 9.0 } else { 7.0 };
        let rect = line(ui, height);
        let width = if next.is_some() {
            (rect.width() - gap) / 2.0
        } else {
            rect.width()
        };
        for (index, window) in row.enumerate() {
            let left = rect.left() + (width + gap) * index as f32;
            let min = egui::pos2(left, rect.top());
            let rect = Rect::from_min_size(min, vec2(width, rect.height()));
            let title = if grouped {
                Some(phrase(ui, antigravity::period(window)).into())
            } else {
                codex.and_then(|siblings| codex::additional_title(language(ui), window, siblings))
            };
            let top = meter(ui, rect, window, colors, title.as_deref());
            if let Some(details) = &window.local_details {
                info.push((top, window, details.as_ref()));
            }
            // The history of the account says it too.
            let card = limit_settings::history_card(ui.ctx()) == QuotaHistory::Hover;
            let detail = window.detail.as_ref();
            let detail = detail.filter(|_| !(card && window.used.is_some()));
            if let Some(detail) = detail {
                let id = ui.scope_id().with(("window", &window.label, window.owner));
                let hit = if window.local_details.is_some() {
                    rect.with_max_x(rect.right() - 16.0)
                } else {
                    rect
                };
                let response = ui.interact(hit, id, Sense::hover());
                response.on_hover_ui(|ui| {
                    ui.label(language(ui).refill(&DETAILS, detail));
                });
            }
        }
    }
    info
}

/// What a window counted, for a card that names the window beside it.
pub(super) fn amount(
    language: Language,
    compact: Compact,
    window: &Window,
    show_used: bool,
) -> Option<String> {
    if window.reset.is_some_and(|reset| reset <= Utc::now()) {
        return None;
    }
    let foot = window.foot.as_ref();
    let foot = foot.map(|foot| foot.text(show_used, |count| compact.count(count)));
    let detail = || Some(language.refill(&DETAILS, window.detail.as_ref()?));
    foot.or_else(detail).filter(|text| !text.is_empty())
}

fn meter(
    ui: &mut Ui,
    rect: Rect,
    window: &Window,
    [color, value_color]: [Color32; 2],
    title: Option<&str>,
) -> Rect {
    let look = Look::of(ui);
    let now = Utc::now();
    let show_used = limit_settings::show_used(ui.ctx());
    let ended = window.reset.is_some_and(|reset| reset <= now);
    let scale = (egui::TextStyle::Small.resolve(ui.style()).size / 9.75).max(1.0);
    let top = Rect::from_min_size(rect.min, vec2(rect.width(), 14.0 * scale));
    let default_title;
    let title = if let Some(title) = title {
        title
    } else {
        default_title = window.title(language(ui), false);
        &default_title
    };
    let value = displayed_value(ui.ctx(), window, show_used, now);
    let small = font(ui, 10.0);
    let lines = [(title, &small, look.muted), (&value, &small, value_color)];
    if window.local_details.is_some() {
        ends(ui, top.with_max_x(top.right() - 16.0), 0.0, lines);
    } else {
        ends(ui, top, 0.0, lines);
    }
    let bar = Rect::from_min_size(top.left_bottom() + vec2(0.0, 4.0), vec2(rect.width(), 6.0));
    let painter = ui.painter();
    if window.shows_meter() {
        painter.rect_filled(bar, 3, look.tint(color, 0.16));
        let share = if ended {
            0.0
        } else {
            // An amount that is left stands beside a bar of what is left.
            window.meter_share(show_used && lead(ui.ctx(), window).is_none())
        };
        let key = ("limit", &window.label, window.owner);
        let share = motion::bar(ui, key, share, motion::watched(ui));
        let amount = lead(ui.ctx(), window).is_some();
        let strong = window.kind == Kind::Session || window.used.is_none() || amount;
        if share > 0.0 {
            let fill = Rect::from_min_size(bar.min, vec2(bar.width() * share, 6.0));
            painter.rect_filled(fill, 3, look.tint(color, if strong { 0.95 } else { 0.68 }));
        }
    }
    let foot = bar.bottom() + 2.0;
    if foot + 9.0 <= rect.bottom() {
        let foot = Rect::from_min_max(egui::pos2(rect.left(), foot), rect.right_bottom());
        let text = window.reset.map_or_else(String::new, |reset| {
            reset_text(language(ui), window.end, reset, now)
        });
        let compact = crate::windows::detail_tokens::compact(ui.ctx());
        let amount = window.foot.as_ref().filter(|_| !ended);
        let amount = amount.map(|amount| amount.text(show_used, |count| compact.count(count)));
        let amount = amount.unwrap_or_default();
        let font = font(ui, 9.0);
        ends(
            ui,
            foot,
            0.0,
            [(&text, &font, look.muted), (&amount, &font, look.muted)],
        );
    }
    top
}

fn detail_button(ui: &mut Ui, row: Rect, window: &Window, details: &[limit_readings::LocalDetail]) {
    let rect = Align::Max.align_size_within_range(14.0, row.x_range());
    let rect = Rect::from_x_y_ranges(rect, row.y_range());
    let id = ui
        .scope_id()
        .with(("provider-details", &window.label, window.owner));
    let response = ui.interact(rect, id, Sense::click());
    let label = phrase(ui, "Provider details");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let look = Look::of(ui);
    let color = if response.hovered() || response.has_focus() {
        look.accent
    } else {
        look.muted.gamma_multiply(0.6)
    };
    let icon = Rect::from_center_size(rect.center(), vec2(11.0, 11.0));
    icons::paint(ui.painter(), icons::INFO, icon, color);
    let content = |ui: &mut Ui| {
        for detail in details {
            ui.label(detail.text(language(ui)));
        }
    };
    let response = response.on_hover_ui(content);
    egui::Popup::menu(&response).show(content);
}

fn displayed_value(
    ctx: &egui::Context,
    window: &Window,
    show_used: bool,
    now: DateTime<Utc>,
) -> String {
    let language = language_of(ctx);
    if window.note_only
        && let Some(usage) = &window.typesafe_usage
    {
        let compact = super::detail_tokens::compact(ctx);
        let shown = |count| {
            let text = compact.count(count);
            if text.bytes().all(|digit| digit.is_ascii_digit()) {
                language.count(count)
            } else {
                text
            }
        };
        let month = language.fill("Month {value}", &[("value", &shown(usage.month))]);
        if let Some(today) = usage.today {
            let today = language.fill("Today {value}", &[("value", &shown(today))]);
            return format!("{today} · {month}");
        }
        return month;
    }
    if window.reset.is_none_or(|reset| reset > now)
        && let Some(lead) = lead(ctx, window)
    {
        return lead;
    }
    value_now(language, window, show_used, now)
}

/// The amount of a window that counts credits or spend, which says more than its percentage.
fn lead(ctx: &egui::Context, window: &Window) -> Option<String> {
    if let Some(Foot::Lead(text)) = &window.foot {
        return Some(text.clone());
    }
    if let Some(credits) = window.credits.filter(|_| window.used.is_some()) {
        let left = credits.left.max(0.0);
        return Some(if left < 100_000.0 {
            format!("{left:.2}")
        } else {
            super::detail_tokens::compact(ctx).count(left as u128)
        });
    }
    let (currency, amount) = window.money.as_ref()?;
    let spent = window.spent && window.label != "Month spent";
    let amount = super::currency::written(currency, amount);
    spent.then(|| language_of(ctx).fill("{amount} spent", &[("amount", &amount)]))
}

/// What a window had left before its reset says nothing about it now.
fn value_now(language: Language, window: &Window, show_used: bool, now: DateTime<Utc>) -> String {
    if window.reset.is_some_and(|reset| reset <= now) {
        return "—".into();
    }
    reading(language, window, show_used)
}

/// What a reading says beside its percentage. The first one that fits counts, so the longer
/// ones come first.
const DETAILS: [&str; 15] = [
    "{used} of {total} credits used",
    "{count} credits used",
    "{used} of {total} requests used",
    "{used} of {total} quota units used",
    "{count} quota units used",
    "{used} used of {total} purchased",
    "{used} used of {total}",
    "{amount} remaining of {total}",
    "{amount} remaining",
    "{share}% of {total}",
    "{used} of {total} used",
    "{amount} used",
    "Key expires {time}",
    "{amount} expires {date}",
    "Monthly tool allowance",
];

pub(super) fn reset_text(
    language: Language,
    end: End,
    reset: DateTime<Utc>,
    now: DateTime<Utc>,
) -> String {
    let (over, later) = match end {
        End::Reset => ("Reset now", "Reset {value}"),
        End::Expiry => ("Expires now", "Expires {value}"),
        End::Mixed => ("Changes now", "Changes in {value}"),
    };
    let left = reset - now;
    if left < TimeDelta::minutes(-1) {
        String::new()
    } else if left <= TimeDelta::zero() {
        language.phrase(over).into()
    } else {
        language.fill(later, &[("value", &countdown(left))])
    }
}

/// The shape of a reading that is on its way.
fn ghost(ui: &mut Ui) {
    let rect = line(ui, 48.0);
    let color = Look::of(ui).overlay(0.09);
    let half = rect.width() / 2.0 - 5.0;
    for (x, y, width, height) in [
        (0.0, 4.0, 74.0, 7.0),
        (0.0, 22.0, 46.0, 7.0),
        (half - 40.0, 22.0, 40.0, 7.0),
        (0.0, 35.0, half, 6.0),
    ] {
        let bar = Rect::from_min_size(rect.min + vec2(x, y), vec2(width, height));
        ui.painter().rect_filled(bar, 3, color);
    }
}

/// Accounts with the least left first. An empty balance has nothing left, and any other reading
/// without a percentage counts as full.
fn by_remaining(a: &Account, b: &Account) -> Ordering {
    let left = |account: &Account| {
        let windows = account.quota.iter().flat_map(|quota| &quota.windows);
        windows
            .filter_map(Window::left_or_empty)
            .fold(100.0, f64::min)
    };
    left(a).total_cmp(&left(b))
}

#[cfg(test)]
mod tests;
