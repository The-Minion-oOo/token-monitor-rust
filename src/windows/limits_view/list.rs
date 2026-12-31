//! The provider list of the AI Tool Limits settings, with the editor for saved credentials.

mod agy;

use super::{Account, status_text};
use crate::desktop_locale::{self, Text, fill, phrase};
use crate::desktop_look::marks::{self, Mark};
use crate::desktop_look::rows::{self, Side, note};
use crate::desktop_look::{Look, icons, outlined, paint, scaled};
use crate::windows::agy_accounts::Accounts as Agy;
use crate::windows::hub_receiver::{self, AccountProvider};
use crate::windows::limit_credentials::Credentials;
use crate::windows::limit_providers::{CATALOG, CLAUDE, CODEX, Entry, Place, Providers};
use crate::windows::limit_readings::Status;
use crate::windows::limit_settings;
use crate::windows::shared_limits::Shared;
use crate::windows::tool_limits::{self, Credential, Reports};
use crate::windows::tool_list::logo;
use crate::windows::{ordered_rows, search_field::clear_on_escape};
use eframe::egui::{self, Align, Color32, Layout, Rect, RichText, Sense, Stroke, Ui, vec2};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

const ROW: f32 = 33.0;
const ACCOUNT_ROW: f32 = 33.0;

#[derive(Default)]
pub(in crate::windows) struct List {
    query: String,
    pub(super) open: Option<&'static str>,
    show_disabled: bool,
    editor: Option<Editor>,
    /// The account whose removal waits for a second click.
    removing: Option<u64>,
    /// What was confirmed is done once the keyring has answered.
    waiting: bool,
    /// An already saved account and whether to scroll to it on the next frame.
    existing: Option<(u64, bool)>,
    /// What went wrong, and for which provider.
    message: Option<(&'static str, &'static str)>,
}

/// What is typed for an account. Its credential is cleared when it goes away, and a saved
/// one is never put here.
struct Editor {
    tool: &'static str,
    check: &'static str,
    slot: Option<u64>,
    name: Option<String>,
    credential: Option<Credential>,
    /// The provider is asked with the credential before it is saved.
    trial: Option<Trial>,
    /// The credential that couldn't be confirmed, and why.
    failed: Option<(Credential, Status)>,
}

/// How a credential is tried out.
pub(in crate::windows) type TryOut =
    fn(&str, Credential, &AtomicBool) -> (Credential, Result<(), Status>);

struct Trial {
    answer: Receiver<(Credential, Result<(), Status>)>,
    cancelled: Arc<AtomicBool>,
}

impl Trial {
    fn start(
        ctx: egui::Context,
        check: &'static str,
        credential: Credential,
        try_out: TryOut,
    ) -> Option<Self> {
        let (sender, answer) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let run = move || {
            let _ = sender.send(try_out(check, credential, &stop));
            ctx.request_repaint();
        };
        let thread = thread::Builder::new().name("limit-trial".into()).spawn(run);
        thread.ok().map(|_| Self { answer, cancelled })
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

/// What the list shows and changes.
pub(in crate::windows) struct Parts<'a> {
    pub(in crate::windows) providers: &'a mut Providers,
    pub(in crate::windows) credentials: &'a mut Credentials,
    pub(in crate::windows) reports: &'a mut Reports,
    pub(in crate::windows) agy: &'a mut Agy,
    pub(in crate::windows) hub: &'a mut hub_receiver::Receiver,
    pub(in crate::windows) accounts: &'a [Account],
    pub(in crate::windows) shared: &'a Shared,
    pub(in crate::windows) try_out: TryOut,
    /// Windows can't open the limit history.
    pub(in crate::windows) history_closed: bool,
}

pub(super) const HISTORY_CLOSED: &str =
    "Windows could not open the limit history. New readings aren't saved until it can.";

impl List {
    #[cfg(test)]
    pub(super) fn testing(&self) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| editor.trial.is_some())
    }

    /// Forgets what was typed.
    pub(in crate::windows) fn close(&mut self) {
        self.editor = None;
        self.removing = None;
        self.waiting = false;
        self.existing = None;
        self.message = None;
    }

    /// Returns whether something was changed. `own` draws what only one provider has, such as the Codex profiles.
    pub(in crate::windows) fn ui(
        &mut self,
        ui: &mut Ui,
        parts: &mut Parts,
        mut own: impl FnMut(&mut Ui, &str),
    ) -> bool {
        if parts.history_closed {
            note(ui, HISTORY_CLOSED);
        }
        note(ui, "Drag a provider to reorder the list.");
        ui.add_space(6.0);
        let hint = phrase(ui, "Search providers");
        let field = ui.make_persistent_id("provider-search");
        let cleared = clear_on_escape(ui, field, &mut self.query);
        let search = rows::text_edit(&mut self.query)
            .id(field)
            .desired_width(f32::INFINITY)
            .char_limit(64)
            .margin(egui::Margin {
                left: 26,
                ..egui::Margin::symmetric(8, 7)
            })
            .hint_text(hint);
        let search = ui.add(search);
        if cleared {
            search.request_focus();
        }
        let icon = search.rect.left_center() + vec2(14.0, 0.0);
        let icon = Rect::from_center_size(icon, vec2(12.0, 12.0));
        paint(ui.painter(), icons::SEARCH, icon, Look::of(ui).muted);
        search.widget_info(|| egui::WidgetInfo::labeled(egui::Role::SearchInput, true, hint));
        ui.add_space(8.0);
        let query = self.query.trim().to_lowercase();
        let matches = |entry: &&Entry| {
            let tool = crate::usage::Tool::ALL
                .into_iter()
                .find(|tool| tool.id() == entry.id);
            let earlier = tool.map_or("", |tool| tool.search_name());
            let names = [entry.id, entry.label, entry.settings_label, earlier];
            names
                .iter()
                .any(|name| name.to_lowercase().contains(&query))
        };
        let on = parts.providers.shown();
        let count = on.len();
        let mut changed = false;
        let offered = CATALOG
            .iter()
            .filter(|entry| parts.providers.offers(entry.id));
        let offered: Vec<_> = offered.collect();
        if !offered.iter().any(matches) {
            note(ui, "No matching entries");
        }
        heading(ui, fill(ui, "Enabled · {count}", &[("count", &count)]));
        let ids: Vec<_> = on.iter().map(|entry| entry.id).collect();
        for (index, entry) in on
            .into_iter()
            .enumerate()
            .filter(|(_, entry)| matches(entry))
        {
            let place = query.is_empty().then_some((index, &ids[..]));
            changed |= self.provider(ui, entry, place, parts, &mut own);
        }
        let off: Vec<_> = offered
            .into_iter()
            .filter(|entry| !parts.providers.enabled(entry.id))
            .collect();
        if off.is_empty() {
            return changed;
        }
        let searching = !query.is_empty();
        if self.disabled(ui, &off) {
            self.show_disabled = !self.show_disabled;
        }
        if searching || self.show_disabled {
            for entry in off.into_iter().filter(matches) {
                changed |= self.provider(ui, entry, None, parts, &mut own);
            }
        }
        if let Some(message) = parts.providers.message() {
            note(ui, message);
        }
        changed
    }

    /// The heading of the providers that are off, with the first marks.
    fn disabled(&self, ui: &mut Ui, off: &[&Entry]) -> bool {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            heading(ui, fill(ui, "Disabled · {count}", &[("count", &off.len())]));
            let look = Look::of(ui);
            let size = vec2(4.0 * 14.0 + 20.0, 20.0);
            if !self.show_disabled && ui.available_width() > 190.0 {
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                for (index, entry) in off.iter().take(5).enumerate() {
                    let center = rect.left_center() + vec2(9.0 + 14.0 * index as f32, 0.0);
                    let painter = ui.painter();
                    painter.circle(center, 9.0, look.panel, Stroke::new(1.0, look.line(0.14)));
                    marks::paint(ui, Mark::Limit(entry.id), center, 10.0, look.muted);
                }
            }
            let (icon, label) = if self.show_disabled {
                (icons::CHEVRON_UP, "Hide")
            } else {
                (icons::CHEVRON_DOWN, "Show all")
            };
            let layout = Layout::right_to_left(Align::Center);
            ui.with_layout(layout, |ui| {
                rows::text_button(ui, icon, Side::Right, label, look.muted).clicked()
            })
            .inner
        })
        .inner
    }

    fn provider(
        &mut self,
        ui: &mut Ui,
        entry: &'static Entry,
        place: Option<(usize, &[&'static str])>,
        parts: &mut Parts,
        extra: &mut impl FnMut(&mut Ui, &str),
    ) -> bool {
        ui.push_id(entry.id, |ui| {
            let mut on = parts.providers.enabled(entry.id);
            let own = parts.accounts.iter();
            let mut status = own
                .filter(|account| on && account.provider.entry().id == entry.id)
                .map(|account| tag(account))
                .max_by_key(|(_, rank)| *rank);
            // Another device can have what this one doesn't ask for.
            let devices = if on {
                Vec::new()
            } else {
                parts.shared.devices(entry.id)
            };
            if !devices.is_empty() {
                status = Some((("Readings available", Level::Quiet), Level::Quiet));
            }
            let row = self.row(ui, entry, place, (status, &devices), &mut on);
            let mut changed = false;
            if row.switched {
                changed = parts.providers.set_enabled(entry.id, on).is_ok();
            }
            if let Some((tool, row)) = row.moved {
                changed |= parts.providers.move_to(Place::Limits, tool, row).is_ok();
            }
            if row.toggled {
                let open = self.open != Some(entry.id);
                self.close();
                self.open = open.then_some(entry.id);
            }
            if self.open == Some(entry.id) {
                changed |= self.details(ui, entry, parts, extra);
            }
            changed
        })
        .inner
    }

    fn row(
        &self,
        ui: &mut Ui,
        entry: &'static Entry,
        place: Option<(usize, &[&'static str])>,
        (status, devices): (Option<Tag>, &[&str]),
        on: &mut bool,
    ) -> Pressed {
        let look = Look::of(ui);
        let name = phrase(ui, entry.settings_label);
        let expanded = self.open == Some(entry.id);
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW));
        let id = ui.scope_id().with("row");
        let sense = if place.is_some() {
            Sense::click_and_drag()
        } else {
            Sense::click()
        };
        let title = rect.with_max_x(rect.right() - 40.0);
        let handle = ui.interact(title, id, sense);
        let ((text, level), _) = status.unwrap_or((("", Level::Quiet), Level::Quiet));
        let text = phrase(ui, text);
        let parts = [name, text].into_iter().filter(|part| !part.is_empty());
        let spoken = parts
            .chain(devices.iter().copied())
            .collect::<Vec<_>>()
            .join(" · ");
        handle.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::DisclosureTriangle, ui.is_enabled(), &spoken)
        });
        ui.ctx()
            .accesskit_node_builder(id, |node| node.set_expanded(expanded));
        let square = |x: f32, size: f32| {
            Rect::from_center_size(
                egui::pos2(rect.left() + x, rect.center().y),
                vec2(size, size),
            )
        };
        let painter = ui.painter();
        if outlined(&handle) {
            let line = Stroke::new(1.5, look.accent);
            painter.rect_stroke(title.shrink(1.0), 6, line, egui::StrokeKind::Inside);
        }
        let chevron = if expanded {
            icons::CHEVRON_DOWN
        } else {
            icons::CHEVRON_RIGHT
        };
        paint(painter, chevron, square(6.0, 12.0), look.muted);
        let center = square(26.0, 14.0).center();
        logo(ui, Mark::Limit(entry.id), center, look.text);
        let color = level.color(ui);
        let small = egui::TextStyle::Small.resolve(ui.style());
        let galley = ui.painter().layout_no_wrap(text.to_owned(), small, color);
        let end = title.right() - 2.0;
        let start = end - galley.size().x;
        let middle = rect.center().y;
        let at = egui::pos2(start, middle - galley.size().y / 2.0);
        ui.painter().galley(at, galley, color);
        let dot = !text.is_empty() && level != Level::Quiet;
        if dot {
            let center = egui::pos2(start - 8.0, middle);
            ui.painter().circle_filled(center, 3.0, color);
        }
        let label = egui::WidgetText::from(name).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            (start - 16.0 - rect.left() - 40.0).max(0.0),
            egui::TextStyle::Body,
        );
        let at = egui::pos2(rect.left() + 40.0, middle - label.size().y / 2.0);
        ui.painter().galley(at, label, look.text);
        let place_of_switch =
            Rect::from_min_max(egui::pos2(rect.right() - 34.0, rect.top()), rect.max);
        let inside = egui::UiBuilder::new()
            .max_rect(place_of_switch)
            .layout(Layout::left_to_right(Align::Center));
        let switched = rows::switch(&mut ui.new_child(inside), entry.settings_label, on);
        let moved = place.and_then(|(index, ids)| {
            let keys = ordered_rows::keys(ui, &handle, index, ids.len() - 1);
            handle.dnd_set_drag_payload(entry.id);
            let dropped = ordered_rows::drop(ui, &handle, entry.id, index, ids);
            keys.map(|row| (entry.id, row)).or(dropped)
        });
        let handle = if devices.is_empty() {
            handle
        } else {
            handle.on_hover_text(devices.join("\n"))
        };
        Pressed {
            toggled: handle.clicked(),
            switched,
            moved,
        }
    }

    fn details(
        &mut self,
        ui: &mut Ui,
        entry: &'static Entry,
        parts: &mut Parts,
        extra: &mut impl FnMut(&mut Ui, &str),
    ) -> bool {
        let mut changed = false;
        rows::frame(ui, |ui| {
            let sources = sources(entry)
                .into_iter()
                .map(|source| phrase(ui, source))
                .collect::<Vec<_>>()
                .join(" + ");
            let look = Look::of(ui);
            ui.horizontal_wrapped(|ui| {
                ui.label(phrase(ui, "Connection"));
                let width = rows::text_width(ui, &sources);
                rows::row_end(ui, width, |ui| {
                    ui.label(RichText::new(&sources).small().color(look.muted))
                });
            });
            note(ui, connection(entry));
            // The accounts that a tool on this computer is signed in to. Saved ones follow below.
            let found = |own: &&Account| {
                own.entry().id == entry.id && own.slot.is_none() && own.status == Status::Ready
            };
            let found = parts.accounts.iter().filter(found);
            // The Antigravity CLI has its own list with the account in use.
            for account in found.filter(|_| entry.id != "antigravity") {
                rows::divider(ui);
                ui.horizontal_wrapped(|ui| {
                    ui.label(crate::desktop_look::bold(ui, account.title(ui)));
                    let connected = phrase(ui, "Connected");
                    let width = rows::text_width(ui, connected);
                    rows::row_end(ui, width, |ui| {
                        let color = Level::Good.color(ui);
                        ui.label(RichText::new(connected).small().color(color))
                    });
                });
            }
        });
        if entry.id == CODEX {
            rows::frame(ui, |ui| {
                extra(ui, entry.id);
                changed |= codex_order(ui, parts);
            });
        } else if entry.id == CLAUDE {
            rows::frame(ui, |ui| {
                let mut asks = parts.providers.asks_claude();
                if rows::switch_row(ui, "Ask Claude Code for its limits", &mut asks) {
                    changed |= parts.providers.set_asks_claude(asks).is_ok();
                }
                extra(ui, entry.id);
                note(
                    ui,
                    "Runs Claude Code’s own usage command at each refresh, without a conversation. Needs Claude Code 2.1.178 or later.",
                );
                if !asks {
                    note(
                        ui,
                        "Set up the Claude Code status line, then refresh after a reply.",
                    );
                }
            });
            changed |= self.saved(ui, entry, parts);
        } else if entry.id == "antigravity" {
            changed |= self.agy_accounts(ui, entry, parts);
        } else if tool_limits::report(entry.id).is_some() {
            rows::frame(ui, |ui| changed |= parts.reports.ui(ui, entry.id));
        } else {
            changed |= self.saved(ui, entry, parts);
            if matches!(entry.id, "opencode" | "workbuddy") {
                rows::frame(ui, |ui| extra(ui, entry.id));
            }
        }
        if let Some(mut own) = parts.providers.own_sign_in(entry.id) {
            rows::frame(ui, |ui| {
                if rows::switch_row(ui, "Use its sign-in on this computer", &mut own) {
                    changed |= parts.providers.set_own_sign_in(entry.id, own).is_ok();
                }
                note(
                    ui,
                    "The app then asks with the sign-in the tool already has. A saved account comes first.",
                );
            });
        }
        let items = parts.providers.items(entry.id, parts.accounts);
        if !items.is_empty() {
            let hidden = items.iter().any(|item| !item.shown);
            let again = hidden.then(|| phrase(ui, "Show all again"));
            let again = rows::card_with_reset(ui, "Visible usage items", again, |ui| {
                for mut item in items {
                    let label = if item.reported {
                        phrase(ui, &item.name).to_owned()
                    } else {
                        let name = phrase(ui, &item.name);
                        fill(ui, "{item} (not reported now)", &[("item", &name)])
                    };
                    if rows::switch_row(ui, &label, &mut item.shown) {
                        let shown = parts.providers.show_item(entry.id, &item.name, item.shown);
                        changed |= shown.is_ok();
                    }
                }
            });
            if again {
                changed |= parts.providers.show_items(entry.id).is_ok();
            }
        }
        let own = parts.accounts.iter();
        let own = own.filter(|account| account.provider.entry().id == entry.id);
        for key in own.filter_map(|account| account.details()?.key.as_ref()) {
            match key.provider {
                AccountProvider::Codex => parts.hub.account_label_ui(ui, &key.key),
                _ => parts.hub.provider_label_ui(ui, key),
            }
        }
        if let Some((_, message)) = self.message.filter(|(tool, _)| *tool == entry.id) {
            note(ui, message);
        }
        ui.add_space(4.0);
        changed
    }

    /// The saved accounts of a provider and the button that adds one.
    fn saved(&mut self, ui: &mut Ui, entry: &'static Entry, parts: &mut Parts) -> bool {
        let checks: Vec<_> = entry
            .adapters
            .iter()
            .copied()
            .filter(|check| tool_limits::takes_credential(check))
            .collect();
        let Some(&first) = checks.first() else {
            return false;
        };
        let mut changed = false;
        rows::frame(ui, |ui| {
            let mut saved: Vec<(u64, &'static str)> = checks
                .iter()
                .flat_map(|&check| {
                    let accounts = parts.credentials.accounts(check);
                    accounts.map(move |account| (account.id, check))
                })
                .collect();
            saved.sort_by_key(|(slot, _)| {
                let shown = parts
                    .accounts
                    .iter()
                    .position(|account| account.slot == Some(*slot));
                (
                    shown.is_none(),
                    shown
                        .or_else(|| parts.providers.account_place(*slot))
                        .unwrap_or(usize::MAX),
                )
            });
            let slots: Vec<_> = saved.iter().map(|(slot, _)| *slot).collect();
            let names = saved.iter().enumerate().map(|(index, (slot, _))| {
                let numbered = || fill(ui, "Account {number}", &[("number", &(index + 1))]);
                let name = parts.credentials.name(*slot);
                name.map_or_else(numbered, Into::into)
            });
            let names: Vec<String> = names.collect();
            // An address that looks like another one once it is masked gets a mark.
            let marked = names.iter().zip(&slots).map(|(name, slot)| {
                let alike = limit_settings::look_alike(name, names.iter().map(String::as_str));
                let shown = limit_settings::account_label(ui.ctx(), name);
                if alike && limit_settings::masks_emails(ui.ctx()) {
                    format!("{shown} · {}", limit_settings::account_mark(*slot))
                } else {
                    shown.into_owned()
                }
            });
            let names: Vec<String> = marked.collect();
            for (index, &(slot, check)) in saved.iter().enumerate() {
                ui.push_id(slot, |ui| {
                    let name = names[index].clone();
                    let moved = movable(ui, &slots, index, &name, |ui| {
                        let account = (slot, check, &name[..]);
                        let others = saved.iter().zip(&names).filter(|own| own.0.1 != check);
                        let others = others.filter(|_| entry.id == "opencode");
                        let others: Vec<_> = others.map(|(own, name)| (own.0, &name[..])).collect();
                        let more = (checks.len() > 1, &others[..]);
                        changed |= self.account(ui, entry, account, more, parts);
                    });
                    changed |= move_account(parts, &slots, moved);
                    if self
                        .editor
                        .as_ref()
                        .is_some_and(|editor| editor.slot == Some(slot))
                    {
                        changed |= self.edit(ui, entry, &checks, parts);
                    }
                });
            }
            let adding = |editor: &Editor| editor.tool == entry.id && editor.slot.is_none();
            if self.editor.as_ref().is_some_and(adding) {
                changed |= self.edit(ui, entry, &checks, parts);
            } else if add_button(ui, entry) {
                self.close();
                self.editor = Some(Editor {
                    tool: entry.id,
                    check: first,
                    slot: None,
                    name: Some(String::new()),
                    credential: Some(Credential::default()),
                    trial: None,
                    failed: None,
                });
            }
            let locked = |own: &Account| own.slot.is_some() && own.status == Status::Locked;
            if parts
                .accounts
                .iter()
                .any(|own| own.entry().id == entry.id && locked(own))
            {
                note(
                    ui,
                    "The keyring of this computer didn’t give the app its key. Your saved accounts are unchanged. Choose Refresh to try again.",
                );
            }
            if let Some(message) = parts.credentials.message() {
                note(ui, message);
            }
        });
        changed
    }

    /// One saved account. `others` can be the same one with another kind of credential.
    /// Returns whether something changed for the checks.
    fn account(
        &mut self,
        ui: &mut Ui,
        entry: &'static Entry,
        (slot, check, name): (u64, &'static str, &str),
        (named, others): (bool, &[(u64, &str)]),
        parts: &mut Parts,
    ) -> bool {
        let look = Look::of(ui);
        let joined = parts.providers.joined_with(slot);
        let joined = others.iter().find(|own| Some(own.0) == joined);
        let state = parts.accounts.iter().find(|own| own.slot == Some(slot));
        let paused = parts.providers.is_paused(slot);
        let (status, level) = match state {
            _ if paused => ("Account paused", Level::Quiet),
            Some(account) => tag(account).0,
            None => match parts.providers.joined_status(slot) {
                Some(status) => status_tag(check, status).0,
                None => ("", Level::Quiet),
            },
        };
        let mut changed = false;
        let title = ui.label(crate::desktop_look::bold(ui, name));
        if let Some((_, scroll)) = self.existing.as_mut().filter(|(id, _)| *id == slot) {
            if std::mem::take(scroll) {
                title.scroll_to_me(Some(Align::Center));
            }
            ui.label(
                RichText::new(phrase(ui, "Already saved"))
                    .small()
                    .color(look.muted),
            );
        }
        if named && let Some((_, label)) = tool_limits::provider(check) {
            ui.label(RichText::new(label).small().color(look.muted));
        }
        let same = |ui: &Ui, name: &str| fill(ui, "Same account as {name}", &[("name", &name)]);
        if let Some((_, name)) = joined {
            ui.label(RichText::new(same(ui, name)).small().color(look.muted));
        }
        let confirming = self.removing == Some(slot);
        let width = if confirming { 190.0 } else { 120.0 };
        rows::row_end(ui, width, |ui| {
            if confirming {
                let confirm = RichText::new(phrase(ui, "Confirm remove"));
                let confirm = confirm.color(ui.visuals().error_fg_color);
                let confirm = ui.button(confirm);
                if confirm.clicked() || self.waiting {
                    self.waiting = !parts.credentials.answered(false);
                    if !self.waiting {
                        self.removing = None;
                        match parts.credentials.remove(slot) {
                            Ok(()) => {
                                if let Err(message) = parts.providers.prune_joins(parts.credentials)
                                {
                                    self.message = Some((entry.id, message));
                                }
                                changed = true;
                            }
                            Err(message) => self.message = Some((entry.id, message)),
                        }
                    }
                }
                if ui.button(phrase(ui, "Cancel")).clicked() {
                    self.close();
                }
                return;
            }
            rows::more_menu(ui, "Account actions", |ui| {
                let key = tool_limits::takes_key(check);
                let replace = if key {
                    "Replace API key"
                } else {
                    "Replace credential"
                };
                let pause = if paused {
                    "Resume account"
                } else {
                    "Pause account"
                };
                let mut editor = Editor {
                    tool: entry.id,
                    check,
                    slot: Some(slot),
                    name: None,
                    credential: None,
                    trial: None,
                    failed: None,
                };
                if ui.button(phrase(ui, "Rename")).clicked() {
                    editor.name = Some(parts.credentials.name(slot).unwrap_or_default().into());
                } else if ui.button(phrase(ui, replace)).clicked() {
                    editor.credential = Some(Credential::default());
                } else if ui.button(phrase(ui, pause)).clicked() {
                    ui.close();
                    changed |= parts.providers.set_paused(slot, !paused).is_ok();
                } else if ui.button(phrase(ui, "Remove account")).clicked() {
                    ui.close();
                    self.close();
                    self.removing = Some(slot);
                }
                if let Some(&(other, _)) = joined {
                    if ui.button(phrase(ui, "Separate the accounts")).clicked() {
                        ui.close();
                        changed |= parts.providers.set_joined(slot, other, false).is_ok();
                    }
                } else {
                    let free = |own: &&(u64, &str)| parts.providers.joined_with(own.0).is_none();
                    let free: Vec<_> = others.iter().filter(free).collect();
                    for &&(other, name) in &free {
                        if ui.button(same(ui, name)).clicked() {
                            ui.close();
                            let session = check == tool_limits::OPENCODE_CONSOLE;
                            let (key, session) = if session {
                                (other, slot)
                            } else {
                                (slot, other)
                            };
                            changed |= parts.providers.set_joined(key, session, true).is_ok();
                        }
                    }
                }
                if editor.name.is_some() || editor.credential.is_some() {
                    ui.close();
                    self.close();
                    self.editor = Some(editor);
                }
            });
            let text = RichText::new(phrase(ui, status)).small();
            ui.label(text.color(level.color(ui)));
        });
        changed
    }

    /// The fields of the account that is added, renamed or gets another credential.
    fn edit(
        &mut self,
        ui: &mut Ui,
        entry: &'static Entry,
        checks: &[&'static str],
        parts: &mut Parts,
    ) -> bool {
        let Some(editor) = &mut self.editor else {
            return false;
        };
        let passed = editor.tried();
        let testing = editor.trial.is_some();
        ui.add_enabled_ui(!testing, |ui| editor.fields(ui, entry, checks));
        let ready = editor.credential.as_ref();
        let ready = ready
            .is_none_or(|credential| tool_limits::destination(editor.check, credential).is_some());
        let failed = editor.failed();
        let anyway = failed.is_some_and(|status| !refused(status));
        let mut save = false;
        let mut cancel = false;
        if let Some(status) = failed {
            note(
                ui,
                match status {
                    Status::NotSetUp => {
                        "This credential cannot read the requested account or plan."
                    }
                    status if refused(status) => "The provider rejected the credential.",
                    _ => "This credential could not be checked now. You can save it anyway.",
                },
            );
        }
        ui.add_space(4.0);
        rows::actions(ui, |ui| {
            let label = if testing {
                "Checking…"
            } else if anyway {
                "Save anyway"
            } else {
                "Save"
            };
            let button = egui::Button::new(phrase(ui, label));
            save = ui
                .add_enabled(ready && !testing && !self.waiting, button)
                .clicked();
            cancel = ui.button(phrase(ui, "Cancel")).clicked();
        });
        if cancel {
            self.close();
            return false;
        }
        if (save || passed || self.waiting)
            && let Some(credential) = &editor.credential
            && let Some(existing) = parts.credentials.matching_saved(editor.check, credential)
        {
            self.close();
            self.existing = Some((existing, true));
            self.message = Some((entry.id, "This credential is already saved."));
            ui.ctx().request_repaint();
            return false;
        }
        if save
            && !anyway
            && let Some(credential) = &editor.credential
        {
            let ctx = ui.ctx().clone();
            editor.trial = Trial::start(ctx, editor.check, credential.clone(), parts.try_out);
            save = editor.trial.is_none();
            ui.ctx().request_repaint();
        }
        save |= passed || self.waiting;
        self.waiting = save && !parts.credentials.answered(true);
        if self.waiting {
            note(ui, "Waiting for the keyring of this computer.");
        }
        if !save || self.waiting {
            return false;
        }
        let saved = editor.save(parts.credentials);
        match saved {
            Ok(()) => self.close(),
            Err(message) => self.message = Some((entry.id, message)),
        }
        if let Err(message) = parts.providers.prune_joins(parts.credentials) {
            self.message = Some((entry.id, message));
        }
        // A credential can be saved even when its name is not.
        true
    }
}

/// The provider said no to a credential, so it isn't saved.
fn refused(status: Status) -> bool {
    matches!(
        status,
        Status::Rejected | Status::SignedOut | Status::ClineSignedOut | Status::NotSetUp
    )
}

impl Editor {
    fn fields(&mut self, ui: &mut Ui, entry: &Entry, checks: &[&'static str]) {
        if self.slot.is_none() {
            let title = fill(ui, "New {provider} account", &[("provider", &entry.label)]);
            ui.label(rows::heading(ui, title));
            if checks.len() > 1 {
                let label = |check| tool_limits::provider(check).map_or(check, |(_, label)| label);
                let before = self.check;
                rows::menu_with(ui, "Credential", label(before), |ui| {
                    for &check in checks {
                        ui.selectable_value(&mut self.check, check, label(check));
                    }
                });
                if self.check != before {
                    self.credential = Some(Credential::default());
                }
            }
        }
        if let Some(name) = &mut self.name {
            let edit = rows::text_edit(name).char_limit(64);
            rows::field(ui, "Name (optional)", edit);
        }
        if let Some(credential) = &mut self.credential {
            tool_limits::credential_ui(ui, self.check, credential);
            // The account goes on with its history.
            if self.slot.is_some() {
                let text = "For another person's key, add an account instead.";
                rows::note(ui, phrase(ui, text));
            }
        }
    }

    /// Takes the answer of the provider. Returns whether it accepted the credential.
    fn tried(&mut self) -> bool {
        let Some(trial) = &self.trial else {
            return false;
        };
        let (credential, result) = match trial.answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                let credential = self.credential.clone().unwrap_or_default();
                (credential, Err(Status::Unavailable))
            }
        };
        self.trial = None;
        self.credential = Some(credential.clone());
        self.failed = result.err().map(|status| (credential, status));
        self.failed.is_none()
    }

    /// Why the credential couldn't be confirmed, until it is changed.
    fn failed(&self) -> Option<Status> {
        let (credential, status) = self.failed.as_ref()?;
        (self.credential.as_ref() == Some(credential)).then_some(*status)
    }

    fn save(&mut self, credentials: &mut Credentials) -> Result<(), &'static str> {
        let slot = match &self.credential {
            Some(credential) => credentials.save(self.slot, self.check, credential)?,
            None => self.slot.ok_or("Could not save the credential.")?,
        };
        // A retry after a failed rename changes this account instead of adding another.
        self.slot = Some(slot);
        self.credential = None;
        match &self.name {
            Some(name) => credentials.rename(slot, name),
            None => Ok(()),
        }
    }
}

/// An account in a line of its own, with a grip once its provider has several. Returns the
/// account that was moved and its new row.
fn movable(
    ui: &mut Ui,
    slots: &[u64],
    index: usize,
    name: &str,
    add: impl FnOnce(&mut Ui),
) -> Option<(u64, usize)> {
    let slot = slots[index];
    rows::divider(ui);
    let height = std::mem::replace(&mut ui.spacing_mut().interact_size.y, ACCOUNT_ROW);
    let line = ui.horizontal_wrapped(|ui| {
        let grip =
            (slots.len() > 1).then(|| ui.allocate_exact_size(vec2(22.0, 28.0), Sense::hover()).0);
        ui.spacing_mut().interact_size.y = height;
        add(ui);
        grip
    });
    ui.spacing_mut().interact_size.y = height;
    let row_rect = line.response.rect;
    let label = desktop_locale::text(ui, Text::DashboardProviderOrderMove);
    let label = label.replace("{name}", name);
    let handle = ordered_rows::quiet_grip(ui, row_rect, line.inner?, &label);
    handle.dnd_set_drag_payload(slot);
    let keys = ordered_rows::keys(ui, &handle, index, slots.len() - 1);
    let row = ui.scope_id().with("row");
    let row = ui.interact(row_rect, row, Sense::hover());
    let dropped = ordered_rows::drop(ui, &row, slot, index, slots);
    keys.map(|row| (slot, row)).or(dropped)
}

fn move_account(parts: &mut Parts, slots: &[u64], moved: Option<(u64, usize)>) -> bool {
    let Some((slot, row)) = moved else {
        return false;
    };
    if parts.providers.move_account(slots, slot, row).is_err() {
        return false;
    }

    let verified = |slot| {
        let mut accounts = parts.accounts.iter().filter(|a| a.slot == Some(slot));
        let account = accounts.next()?;
        if accounts.next().is_some() {
            return None;
        }
        account.details()?.key.as_ref()
    };
    if let Some(moved_account) = verified(slot) {
        let provider = moved_account.provider;
        let mut ordered: Vec<_> = slots
            .iter()
            .filter_map(|&slot| {
                let account = verified(slot).filter(|account| account.provider == provider)?;
                Some((parts.providers.account_place(slot)?, account.key.clone()))
            })
            .collect();
        ordered.sort_by_key(|(place, _)| *place);
        let mut seen = std::collections::BTreeSet::new();
        let keys = ordered
            .into_iter()
            .filter_map(|(_, key)| seen.insert(key.clone()).then_some(key))
            .collect();
        parts.hub.queue_account_order(provider, keys);
    }
    true
}

/// The order of the Codex accounts of this computer, once there are several.
fn codex_order(ui: &mut Ui, parts: &mut Parts) -> bool {
    let own = parts.accounts.iter();
    let own = own.filter(|account| account.entry().id == CODEX);
    let own: Vec<_> = own
        .filter_map(|account| Some((account.slot?, account.title(ui))))
        .collect();
    let slots: Vec<_> = own.iter().map(|(slot, _)| *slot).collect();
    let mut changed = false;
    for (index, (slot, name)) in own.iter().enumerate().filter(|_| own.len() > 1) {
        ui.push_id(slot, |ui| {
            let moved = movable(ui, &slots, index, name, |ui| _ = ui.label(name));
            changed |= move_account(parts, &slots, moved);
        });
    }
    changed
}

struct Pressed {
    toggled: bool,
    switched: bool,
    moved: Option<(&'static str, usize)>,
}

/// How much a status asks for attention.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Level {
    Quiet,
    Good,
    Warning,
}

impl Level {
    fn color(self, ui: &Ui) -> Color32 {
        match self {
            Self::Quiet => Look::of(ui).muted,
            Self::Good => crate::windows::appearance::Palette::workspace(ui).success(),
            Self::Warning => ui.visuals().warn_fg_color,
        }
    }
}

/// The status beside a provider or an account. The last value is what matters most when
/// several are combined.
type Tag = ((&'static str, Level), Level);

fn tag(account: &Account) -> Tag {
    status_tag(account.provider.id(), account.status)
}

fn status_tag(check: &str, status: Status) -> Tag {
    let (text, level) = match status {
        Status::Ready => ("Live", Level::Good),
        Status::Idle => ("", Level::Quiet),
        Status::Pending => ("Checking…", Level::Quiet),
        _ => {
            let action = tool_limits::credential_action(check, status);
            let quiet = status == Status::NotSetUp;
            let level = if quiet { Level::Quiet } else { Level::Warning };
            (action.unwrap_or(status_text(status)), level)
        }
    };
    ((text, level), level)
}

fn heading(ui: &mut Ui, text: String) {
    let color = Look::of(ui).muted;
    ui.label(
        crate::desktop_look::bold(ui, text)
            .size(scaled(ui, 10.0))
            .color(color),
    );
}

/// Where the readings of a provider come from.
fn sources(entry: &Entry) -> Vec<&'static str> {
    let mut sources = Vec::new();
    if matches!(entry.id, CODEX | CLAUDE) {
        sources.push("CLI");
    }
    for &check in entry.adapters {
        if check == tool_limits::OPENCODE_LOCAL {
            continue;
        }
        let source = if tool_limits::report(check).is_some() {
            "Pasted report"
        } else if tool_limits::reads_a_cli(check) {
            "CLI"
        } else if tool_limits::takes_key(check) {
            "API key"
        } else if tool_limits::takes_credential(check) {
            "Web"
        } else {
            "OAuth"
        };
        let found = tool_limits::reads_a_sign_in(check) && tool_limits::takes_credential(check);
        for source in [Some(source), found.then_some("Environment variable")] {
            sources.extend(source.filter(|source| !sources.contains(source)));
        }
    }
    sources
}

fn connection(entry: &Entry) -> &'static str {
    let any = |test: fn(&str) -> bool| entry.adapters.iter().any(|check| test(check));
    let found = matches!(entry.id, CODEX | CLAUDE)
        || any(tool_limits::reads_a_cli)
        || any(tool_limits::reads_a_sign_in);
    match (found, any(tool_limits::takes_credential)) {
        (true, true) => "Detect or add accounts",
        (true, false) => "Auto-detected on this device",
        (false, _) if any(tool_limits::takes_key) => "Paste an API key",
        (false, true) => "Paste a Web credential",
        (false, false) => "Paste a usage report",
    }
}

/// A dashed button across the card.
fn add_button(ui: &mut Ui, entry: &Entry) -> bool {
    let name = phrase(ui, entry.label);
    let label = fill(ui, "+ Add {provider} account", &[("provider", &name)]);
    let size = vec2(ui.available_width(), 30.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    let look = Look::of(ui);
    let lit = response.hovered() || outlined(&response);
    if lit {
        ui.painter().rect_filled(rect, 8, look.overlay(0.06));
    }
    let color = if outlined(&response) {
        look.accent
    } else {
        look.line(0.24)
    };
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
        rect.left_top(),
    ];
    let line = Stroke::new(1.0, color);
    ui.painter()
        .extend(egui::Shape::dashed_line(&corners, line, 4.0, 3.0));
    let text = egui::WidgetText::from(label).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        rect.width() - 16.0,
        egui::TextStyle::Body,
    );
    let at = rect.center() - text.size() / 2.0;
    let color = if lit { look.text } else { look.muted };
    ui.painter().galley(at, text, color);
    response.clicked()
}

/// A change to the order on Home or on the Dashboard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::windows) enum Change {
    Move(&'static str, usize),
    Show(&'static str, bool),
    /// Back to the lowest first.
    Reset,
}

/// The order of the providers on Home or on the Dashboard. Home can also leave some out,
/// and then `shown` says which ones it has.
pub(in crate::windows) fn order(
    ui: &mut Ui,
    entries: &[&'static Entry],
    ordered: bool,
    shown: Option<&dyn Fn(&str) -> bool>,
) -> Option<Change> {
    let mut change = None;
    let ids: Vec<_> = entries.iter().map(|entry| entry.id).collect();
    for (index, entry) in entries.iter().enumerate() {
        // The same id in every row keeps the focus on a provider that moves.
        let id = ui.make_persistent_id(("limit-order", entry.id));
        ui.scope_builder(egui::UiBuilder::new().scope_id(id), |ui| {
            let name = phrase(ui, entry.settings_label);
            let line = ui.horizontal(|ui| {
                let label = desktop_locale::text(ui, Text::DashboardProviderOrderMove);
                let handle = ordered_rows::grip(ui, &label.replace("{name}", name));
                handle.dnd_set_drag_payload(entry.id);
                let (icon, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                let color = Look::of(ui).text;
                logo(ui, Mark::Limit(entry.id), icon.center(), color);
                ui.label(name);
                if let Some(shown) = shown {
                    let mut on = shown(entry.id);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if rows::switch(ui, entry.settings_label, &mut on) {
                            change = Some(Change::Show(entry.id, on));
                        }
                    });
                }
                handle
            });
            let rect = line.response.rect;
            let keys = ordered_rows::keys(ui, &line.inner, index, ids.len() - 1);
            let row = ui.interact(rect, ui.scope_id().with("row"), Sense::hover());
            let dropped = ordered_rows::drop(ui, &row, entry.id, index, &ids);
            let dropped = dropped.map(|(id, row)| Change::Move(id, row));
            let moved = keys.map(|row| Change::Move(entry.id, row)).or(dropped);
            change = change.or(moved);
        });
    }
    if ordered {
        let reset = desktop_locale::text(ui, Text::DashboardLimitAutomaticOrder);
        if ui.button(reset).clicked() {
            change = Some(Change::Reset);
        }
    }
    change
}

/// The providers Home shows and their order.
pub(in crate::windows) fn home_order(ui: &mut Ui, providers: &mut Providers) {
    let entries = providers.shown_in(Place::Home);
    if entries.is_empty() {
        return;
    }
    note(
        ui,
        "Choose which limit providers appear on Home. Default is least remaining first; drag here to use a custom order.",
    );
    let shown = |id: &str| providers.on_home(id);
    let ordered = providers.is_ordered(Place::Home);
    let change = order(ui, &entries, ordered, Some(&shown));
    if let Some(change) = change
        && let Err(message) = providers.apply(Place::Home, change)
    {
        note(ui, message);
    }
}
