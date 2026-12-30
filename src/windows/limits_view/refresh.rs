//! Asks for one account again and says how that went.

use super::super::TrayApp;
use super::{Account, font};
use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::{Look, icons, paint};
use crate::windows::limit_checks::Checks;
use crate::windows::limit_providers::{CLAUDE, CODEX};
use crate::windows::limit_readings::{Provider, Status};
use crate::windows::motion;
use crate::windows::tool_limits::{OPENCODE_CONSOLE, OPENCODE_LOCAL};
use eframe::egui::{self, Align2, Rect, Sense, Ui, vec2};
use std::time::{Duration, Instant};

/// The shortest time the spinner shows, so an answer that comes at once can be seen.
const SPIN: Duration = Duration::from_millis(800);
/// How long the reason of a failure stays.
const HOLD: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, PartialEq)]
enum Asked {
    /// The reader of Codex or Claude Code.
    Reader,
    /// One background check, or all of the provider.
    Check(u64),
    Tool(u64),
}

/// A click on the refresh button of an account.
pub(in crate::windows) struct Refresh {
    provider: Provider,
    slot: Option<u64>,
    /// The console session that the user joined with it.
    joined: Option<u64>,
    asked: Asked,
    since: Instant,
    /// How it ended and when that was first shown.
    ended: Option<(Status, Instant)>,
}

impl Refresh {
    #[cfg(test)]
    pub(super) fn of(account: &Account, status: Option<Status>) -> Self {
        Self {
            provider: account.provider,
            slot: account.slot,
            joined: None,
            asked: Asked::Reader,
            since: Instant::now(),
            ended: status.map(|status| (status, Instant::now())),
        }
    }

    fn is_of(&self, account: &Account) -> bool {
        (self.provider, self.slot) == (account.provider, account.slot)
    }

    /// The status its check left, once that has ended.
    fn result(&self, checks: &Checks) -> Option<Status> {
        let (id, whole) = match self.asked {
            Asked::Reader => return None,
            Asked::Check(id) => (id, false),
            Asked::Tool(id) => (id, true),
        };
        let own = |provider: Provider, slot: Option<u64>| {
            let tool = provider.entry().id == self.provider.entry().id;
            let joined = slot.is_some() && slot == self.joined;
            tool && (whole || joined || (provider, slot) == (self.provider, self.slot))
        };
        if checks.waits(id, own) {
            return None;
        }
        let states = checks.states();
        let mut own = states
            .iter()
            .filter(|own_state| own(own_state.provider, own_state.account));
        let first = own.next()?.status;
        let read = first == Status::Ready || own.any(|state| state.status == Status::Ready);
        Some(if read { Status::Ready } else { first })
    }

    fn mark(&self) -> Mark {
        match self.ended {
            None => Mark::Busy,
            Some((Status::RateLimited, _)) => Mark::Failed("Cooling down, try later"),
            Some(_) => Mark::Failed("Refresh failed"),
        }
    }
}

/// What the button of an account shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Mark {
    Idle,
    Busy,
    Failed(&'static str),
}

pub(super) fn mark(refreshes: &[Refresh], account: &Account) -> Mark {
    let own = refreshes.iter().find(|refresh| refresh.is_of(account));
    own.map_or(Mark::Idle, Refresh::mark)
}

impl TrayApp {
    /// Asks for an account again. Without a check of its own that is every check of its
    /// provider, as after a sign-in.
    pub(super) fn refresh_account(&mut self, ctx: &egui::Context, index: usize) {
        let account = &self.limit_accounts[index];
        let (provider, slot, tool) = (account.provider, account.slot, account.entry().id);
        self.refreshes.retain(|refresh| !refresh.is_of(account));
        // The estimate stands in for checks that failed, so those are tried again.
        let own = provider.id() != OPENCODE_LOCAL;
        let joined = slot
            .filter(|_| provider.id() == "opencode")
            .and_then(|slot| self.limit_providers.joined_console(slot));
        let joined = joined.filter(|_| self.limit_checks.holds(OPENCODE_CONSOLE, joined));
        let asked = if own && self.limit_checks.holds(provider.id(), slot) {
            if joined.is_some() {
                self.limit_checks.refresh_account(OPENCODE_CONSOLE, joined);
            }
            Asked::Check(self.limit_checks.refresh_account(provider.id(), slot))
        } else if tool == CODEX && self.codex_limits.refresh(ctx)
            || tool == CLAUDE && self.claude_limits.refresh(ctx)
        {
            Asked::Reader
        } else {
            Asked::Tool(self.limit_checks.refresh(Some(tool)))
        };
        self.refreshes.push(Refresh {
            provider,
            slot,
            joined,
            asked,
            since: Instant::now(),
            ended: None,
        });
        ctx.request_repaint();
    }

    /// Notes which refreshes have ended, and forgets the ones that were shown.
    pub(super) fn settle_refreshes(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let mut refreshes = std::mem::take(&mut self.refreshes);
        refreshes.retain_mut(|refresh| {
            if refresh.ended.is_none() {
                let shown = refresh.since + SPIN;
                if now < shown {
                    ctx.request_repaint_after(shown - now);
                    return true;
                }
                let status = match refresh.asked {
                    Asked::Reader => {
                        let codex = refresh.provider.entry().id == CODEX;
                        let [codex_limits, claude] = self.limit_readers();
                        let limits = if codex { codex_limits } else { claude };
                        limits.outcome().map(|_| limits.status())
                    }
                    _ => refresh.result(&self.limit_checks),
                };
                let Some(status) = status else { return true };
                refresh.ended = Some((status, now));
            }
            let quiet = [
                Status::Ready,
                Status::Idle,
                Status::Pending,
                Status::NotSetUp,
            ];
            let left = refresh.ended.and_then(|(status, at)| {
                (at + HOLD)
                    .checked_duration_since(now)
                    .filter(|left| !quiet.contains(&status) && !left.is_zero())
            });
            left.inspect(|left| ctx.request_repaint_after(*left))
                .is_some()
        });
        self.refreshes = refreshes;
    }
}

/// The refresh button at `rect`. It shows while the pointer is over its account or it has the
/// focus. What went wrong stands behind it.
pub(super) fn button(ui: &Ui, account: &Account, rect: Rect, hovered: bool, mark: Mark) -> bool {
    let id = ui.scope_id().with(("refresh", account.place.0));
    let button = ui.interact(rect.expand(4.0), id, Sense::click());
    let name = account.heading(ui, true);
    let label = fill(ui, "Refresh {name}", &[("name", &name)]);
    let failed = match mark {
        Mark::Failed(reason) => phrase(ui, reason),
        _ => "",
    };
    button.widget_info(|| {
        let label = format!("{label} {failed}");
        egui::WidgetInfo::labeled(egui::Role::Button, true, label.trim_end())
    });
    let look = Look::of(ui);
    if mark == Mark::Busy {
        motion::spinner(ui, rect.center(), 8.0, look.muted, motion::allowed());
    } else if hovered || button.has_focus() || !failed.is_empty() {
        let lit = button.hovered() || button.has_focus();
        let color = if lit { look.text } else { look.muted };
        let sign = Rect::from_center_size(rect.center(), vec2(7.5, 7.5));
        paint(ui.painter(), icons::REFRESH, sign, color);
    }
    if !failed.is_empty() {
        let color = match mark {
            Mark::Failed("Refresh failed") => ui.visuals().error_fg_color,
            _ => crate::windows::appearance::Palette::workspace(ui).caution(),
        };
        let at = rect.right_center() + vec2(6.0, 0.0);
        let at_left = Align2::LEFT_CENTER;
        ui.painter()
            .text(at, at_left, failed, font(ui, 10.0), color);
    }
    button.on_hover_text(&label).clicked() && mark != Mark::Busy
}
