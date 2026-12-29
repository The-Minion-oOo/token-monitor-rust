use super::super::dashboard_drawer::{self as drawer, Mark};
use super::super::dashboard_work;
use super::super::home::session_rows::{state_mark, state_name};
use super::super::session_settings;
use super::super::sessions::{RowLive, context_color, paint_status};
use super::graph::{Details, Graph, Key, Node};
use super::{Data, Palette, detail_tokens};
use crate::desktop_locale::{self, Text, phrase};
use crate::desktop_look::{Look, bold, bold_font, font, icons, scaled};
use crate::session_history::GroupKind;
use crate::usage::Tool;
use eframe::egui::{self, Align2, Color32, Rect, Response, RichText, Stroke, Ui, pos2, vec2};

pub(super) const HUB_HEIGHT: f32 = 57.5;
pub(super) const ENDPOINT_HEIGHT: f32 = 51.0;
const PADDING: egui::Vec2 = vec2(11.0, 8.0);

/// The second line of a session card.
struct Session<'a> {
    live: Option<RowLive<'a>>,
    model: String,
    /// How many sessions share the card.
    badge: Option<String>,
    /// A group that no conversation started.
    automatic: bool,
}

impl<'a> Session<'a> {
    fn of(ui: &Ui, node: &Node, data: &Data<'a>) -> Option<Self> {
        let Details::Session { entry, .. } = node.details else {
            return None;
        };
        let report = data.page.report?;
        let entry = &report.entries[entry];
        let (live, model) = data.rows.describe(ui, data.page, report, entry);
        Some(Self {
            live,
            model,
            badge: dashboard_work::badge(desktop_locale::language(ui), entry),
            automatic: !matches!(entry.kind, None | Some(GroupKind::Subagents)),
        })
    }
}

pub(super) fn draw(
    ui: &mut Ui,
    node: &Node,
    height: f32,
    limit: u128,
    workspace: Option<&str>,
    data: &Data<'_>,
) -> Response {
    let language = desktop_locale::language(ui);
    let units = detail_tokens::Mode::read(ui);
    let palette = Palette::workspace(ui);
    let look = Look::of(ui);
    let accent = node
        .accent
        .map_or(palette.secondary, |tool| palette.tool_color(tool));
    let count = node.usage.tokens.map_or_else(
        || "—".to_owned(),
        |amount| units.compact_count(amount, language),
    );
    let priced = node.usage.priced();
    let cost = priced.map_or_else(
        || "—".to_owned(),
        |amount| {
            let formatted = data.page.display.dashboard_cost(language, amount);
            if node.usage.unpriced > 0 {
                format!("≈{formatted}")
            } else {
                formatted
            }
        },
    );
    let rate = device_rate(ui, &node.key, data);
    let active = node.active_count > 0 || rate.is_some();
    let session = Session::of(ui, node, data);
    let live = session.as_ref().and_then(|session| session.live);
    let used = live
        .and_then(|live| live.context)
        .map(|context| format!("{}%", session_settings::context_percent(ui, context)));
    let mut strong = false;
    let mut tools = &[][..];
    let (left, right) = match &node.details {
        Details::Device => {
            let sessions = active_text(language, node.active_count);
            strong = rate.is_some();
            let place = workspace.unwrap_or_default().to_owned();
            (rate.unwrap_or(place), sessions.unwrap_or_default())
        }
        Details::Workspace(amounts) => {
            tools = amounts;
            (String::new(), cost)
        }
        Details::Session { .. } => match session {
            Some(session) if session.automatic => {
                (session.model, session.badge.unwrap_or_default())
            }
            Some(session) => {
                let model = if session.model.is_empty() {
                    node.accent.map_or("", |tool| tool.name()).to_owned()
                } else {
                    session.model
                };
                let parts = [Some(model), session.badge].into_iter().flatten();
                let left = parts.collect::<Vec<_>>().join(" · ");
                (left, used.clone().unwrap_or(cost))
            }
            None => (String::new(), cost),
        },
        Details::Attribution => (String::new(), cost),
    };
    let marks = &tools[..tools.len().min(3)];
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let interactive = node.key != Key::Unclassified;
    let response = ui.interact(
        rect,
        ui.make_persistent_id(("flow-node", node.key.display_id())),
        if interactive {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let state = match node.details {
        Details::Session {
            state, finished, ..
        } => Some((state, finished)),
        _ => None,
    };
    let status = state.and_then(|(state, finished)| state_name(state, finished));
    let status = status.map_or("", |name| phrase(ui, name));
    response.widget_info(|| {
        let mut label = format!("{} · {count} {}", node.label, language.text(Text::Tokens));
        for value in [status, &left, &right] {
            if !value.is_empty() && value != "—" {
                label.push_str(" · ");
                label.push_str(value);
            }
        }
        if used.is_some() {
            label.push(' ');
            label.push_str(language.text(Text::DashboardFlowContext));
        }
        for (tool, _) in marks {
            label.push_str(" · ");
            label.push_str(tool.name());
        }
        if priced.is_none() && !matches!(node.details, Details::Device) {
            label.push_str(" · ");
            label.push_str(language.text(Text::CostUnavailable));
        } else if node.usage.unpriced > 0 {
            label.push_str(" · ");
            label.push_str(language.text(Text::DashboardActivityPartial));
        }
        let role = if interactive {
            egui::Role::Button
        } else {
            egui::Role::Label
        };
        egui::WidgetInfo::labeled(role, ui.is_enabled(), label)
    });
    let border = if response.has_focus() {
        palette.accent
    } else if active {
        look.line(0.066) + accent.gamma_multiply(0.34)
    } else if response.hovered() {
        look.line(0.22)
    } else {
        look.line(0.085)
    };
    let fill = if response.hovered() {
        look.overlay(0.042)
    } else {
        Color32::TRANSPARENT
    };
    if active {
        glow(ui, rect, accent);
    }
    let painter = ui.painter();
    crate::desktop_look::bordered(painter, rect, 10, fill, Stroke::new(1.0, border));
    let inner = rect.shrink2(PADDING);
    let title = inner.top() + scaled(ui, 7.0);
    let (mark, size) = match &node.key {
        Key::Device => (Mark::Device, 12.0),
        Key::ScopedDevice(owner) => (
            data.page
                .device(owner.as_deref())
                .map_or(Mark::Device, |device| {
                    super::super::device_work::device_mark(ui, device)
                }),
            12.0,
        ),
        Key::Workspace(_) => (Mark::Workspace, 10.0),
        Key::Tool(tool) => (Mark::tool(*tool), 13.0),
        Key::Model(model) => (Mark::model(model, palette.model_color(model)), 14.0),
        _ => (node.accent.map_or(Mark::Swatch(accent), Mark::tool), 14.0),
    };
    let size = match mark {
        Mark::Swatch(_) => 8.0,
        _ => size,
    };
    mark.paint(ui, pos2(inner.left() + size * 0.5, title), size, active);
    let mut x = inner.left() + size + 6.0;
    if let Some((state, finished)) = state {
        state_mark(ui, pos2(x + 5.5, title), state, finished, palette);
        x += 17.0;
    }
    let value = drawer::text(
        ui,
        pos2(inner.right(), title),
        Align2::RIGHT_CENTER,
        &count,
        bold_font(ui, 11.0),
        palette.text.gamma_multiply(0.9),
        inner.width(),
    );
    drawer::text(
        ui,
        pos2(x, title),
        Align2::LEFT_CENTER,
        &node.label,
        bold_font(ui, 11.5),
        palette.text,
        value.left() - 7.0 - x,
    );
    let line = title + scaled(ui, 17.0);
    let small = font(ui, 10.0);
    let status = live.filter(|live| live.context.is_some()).and_then(|live| {
        let corner = pos2(inner.right(), line - small.size * 0.6);
        paint_status(ui, corner, &small, live, palette)
    });
    let end = status.unwrap_or_else(|| {
        let color = if state.is_some()
            && matches!(node.key, Key::Group(kind, ..) if kind != GroupKind::Subagents)
        {
            palette.text.gamma_multiply(0.82)
        } else {
            palette.readable()
        };
        let at = pos2(inner.right(), line);
        let width = inner.width();
        drawer::text(
            ui,
            at,
            Align2::RIGHT_CENTER,
            &right,
            small.clone(),
            color,
            width,
        )
    });
    let mut x = inner.left();
    for &(tool, _) in marks {
        Mark::tool(tool).paint(ui, pos2(x + 5.25, line), 10.5, active);
        x += 15.0;
    }
    if strong {
        let place = Rect::from_center_size(pos2(x + 5.0, line), vec2(10.0, 10.0));
        icons::paint(
            painter,
            icons::BOLT,
            place,
            palette.text.gamma_multiply(0.9),
        );
        x += 15.0;
    }
    let color = if strong {
        palette.text.gamma_multiply(0.9)
    } else {
        palette.readable()
    };
    let width = end.left() - 6.0 - x;
    drawer::text(
        ui,
        pos2(x, line),
        Align2::LEFT_CENTER,
        &left,
        small,
        color,
        width,
    );
    if height == scaled(ui, HUB_HEIGHT) {
        bar(ui, node, tools, inner, limit, (accent, active));
    }
    response
}

/// A soft light around a card.
fn glow(ui: &Ui, card: Rect, color: Color32) {
    for (step, strength) in [0.19, 0.043, 0.035, 0.028, 0.021, 0.013]
        .into_iter()
        .enumerate()
    {
        let card = card.expand(step as f32);
        let ring = Stroke::new(1.0, color.gamma_multiply(strength));
        let radius = 10 + step as u8;
        ui.painter()
            .rect_stroke(card, radius, ring, egui::StrokeKind::Outside);
    }
}

/// The share of the largest card, split between the tools.
fn bar(
    ui: &Ui,
    node: &Node,
    tools: &[(Tool, u128)],
    inner: Rect,
    limit: u128,
    (accent, active): (Color32, bool),
) {
    let palette = Palette::workspace(ui);
    let painter = ui.painter();
    let track = Rect::from_min_size(
        pos2(inner.left(), inner.bottom() - 2.5),
        vec2(inner.width(), 2.5),
    );
    painter.rect_filled(track, 2, Look::of(ui).overlay(0.06));
    let Some(tokens) = node.usage.tokens.filter(|&amount| amount > 0) else {
        return;
    };
    let portion = (tokens as f32 / limit.max(1) as f32).clamp(0.04, 1.0);
    let mut left = track.left();
    let mut part = |amount: u128, color: Color32| {
        let width = track.width() * portion * (amount as f64 / tokens as f64) as f32;
        let radius = if tools.len() > 1 { 0 } else { 2 };
        let size = vec2(width, track.height());
        painter.rect_filled(
            Rect::from_min_size(pos2(left, track.top()), size),
            radius,
            color,
        );
        left += width;
    };
    if matches!(node.details, Details::Device) {
        part(
            tokens,
            palette
                .text
                .gamma_multiply(if active { 0.56 } else { 0.34 }),
        );
    } else if tools.is_empty() {
        part(tokens, accent);
    }
    for &(tool, amount) in tools {
        part(amount, palette.tool_color(tool));
    }
}

fn active_text(language: desktop_locale::Language, count: usize) -> Option<String> {
    (count > 0).then(|| dashboard_work::active_text(language, count))
}

/// The outline of a card, for a device with no usage yet.
pub(super) fn ghost(ui: &mut Ui, height: f32) {
    let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), height));
    let color = Palette::workspace(ui).secondary.gamma_multiply(0.14);
    let painter = ui.painter();
    painter.rect_stroke(rect, 10, Stroke::new(1.0, color), egui::StrokeKind::Inside);
    let inner = rect.shrink2(PADDING);
    let bar = |left: f32, center: f32, width: f32, height: f32| {
        let min = egui::pos2(left, center - height * 0.5);
        painter.rect_filled(
            Rect::from_min_size(min, egui::vec2(width, height)),
            2,
            color,
        );
    };
    let title = inner.top() + scaled(ui, 7.0);
    let meta = title + scaled(ui, 17.0);
    bar(inner.left(), title, 10.0, 10.0);
    bar(inner.left() + 15.0, title, inner.width() * 0.42, 6.0);
    bar(inner.right() - 34.0, title, 34.0, 6.0);
    bar(inner.left(), meta, inner.width() * 0.3, 6.0);
    bar(inner.right() - 26.0, meta, 26.0, 6.0);
    if height == scaled(ui, HUB_HEIGHT) {
        bar(inner.left(), inner.bottom() - 1.25, inner.width(), 2.5);
    }
}

/// A row with one part on the left and one on the right.
fn sides(ui: &mut Ui, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            right(ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), left);
        });
    });
}

fn device_rate(ui: &Ui, key: &Key, data: &Data<'_>) -> Option<String> {
    if !data.page.current {
        return None;
    }
    match key {
        Key::Device => data.page.rate_text(ui),
        Key::ScopedDevice(owner) => {
            let device = data.page.device(owner.as_deref())?;
            let rate = device.live_rate(std::time::Instant::now())?;
            Some(format!(
                "{} tok/s",
                super::super::token_rate::amount(ui, rate)
            ))
        }
        _ => None,
    }
}

pub(super) fn details(ui: &mut Ui, graph: &Graph, node: &Node, data: &Data<'_>) {
    let language = desktop_locale::language(ui);
    let units = detail_tokens::Mode::read(ui);
    let palette = Palette::workspace(ui);
    let points = scaled(ui, 11.0);
    let small = |text: &str| RichText::new(text).size(points);
    let muted = |text: &str| small(text).color(palette.readable());
    ui.set_width(236.0);
    ui.label(bold(ui, &node.label).size(scaled(ui, 13.0)));
    let device = (graph.devices().len() == 1).then(|| graph.devices()[0].label.clone());
    let meta = match &node.details {
        Details::Device => [
            graph.device_workspace.clone(),
            device_rate(ui, &node.key, data),
        ],
        Details::Workspace(_) => [device, active_text(language, node.active_count)],
        Details::Session {
            workspace, entry, ..
        } => {
            let owner = data.page.report.and_then(|report| {
                let entry = report.entries.get(*entry)?;
                data.page.device_name(report.entry_device(entry)?)
            });
            [owner.map(str::to_owned), workspace.clone()]
        }
        Details::Attribution => [device, None],
    };
    let meta = meta.into_iter().flatten().collect::<Vec<_>>().join(" · ");
    if !meta.is_empty() {
        ui.label(muted(&meta));
    }
    let total = node.usage.tokens.map_or_else(
        || "—".to_owned(),
        |tokens| units.compact_count(tokens, language),
    );
    let priced = node.usage.priced();
    let cost = priced.map_or_else(
        || language.text(Text::CostUnavailable).to_owned(),
        |usd| data.page.display.dashboard_cost(language, usd),
    );
    sides(
        ui,
        |ui| {
            ui.label(bold(ui, total).size(scaled(ui, 16.0)));
            ui.label(muted(language.text(Text::DashboardActivityTokens)));
        },
        |ui| {
            ui.label(bold(ui, cost).size(scaled(ui, 12.0)));
        },
    );
    if node.usage.unpriced > 0 && priced.is_some() {
        ui.label(muted(language.text(Text::DashboardActivityPartial)));
    }
    let session = Session::of(ui, node, data);
    if session.is_none() && node.sources.is_empty() {
        return;
    }
    ui.add_space(3.0);
    let (_, rule) = ui.allocate_space(vec2(ui.available_width(), 1.0));
    ui.painter()
        .hline(rule.x_range(), rule.center().y, (1.0, drawer::line(ui)));
    ui.add_space(2.0);
    for source in &node.sources {
        let color = match &source.key {
            Key::Tool(tool) => palette.tool_color(*tool),
            Key::Model(model) => palette.model_color(model),
            _ => palette.secondary,
        };
        sides(
            ui,
            |ui| {
                let (mark, _) = ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter().rect_filled(mark, 2.0, color);
                ui.add(egui::Label::new(small(&source.label)).truncate());
            },
            |ui| {
                if let Some(total) = node.usage.tokens.filter(|&total| total > 0) {
                    let share = source.tokens as f64 * 100.0 / total as f64;
                    ui.label(muted(&format!("{share:.1}%")));
                }
                ui.label(small(&units.compact_count(source.tokens, language)));
            },
        );
    }
    let Some(session) = session else { return };
    sides(
        ui,
        |ui| {
            ui.add(egui::Label::new(small(&session.model)).truncate());
        },
        |ui| {
            if let Some(badge) = &session.badge {
                ui.label(muted(badge));
            }
        },
    );
    if let Some(context) = session.live.and_then(|live| live.context) {
        let left = context.percent_left();
        let shown = session_settings::context_percent(ui, context);
        let tone = context_color(left, palette);
        sides(
            ui,
            |ui| {
                ui.label(muted(language.text(Text::DashboardFlowContext)));
                let size = vec2(ui.available_width(), 3.0);
                let (track, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let mut fill = track;
                fill.set_width(track.width() * f32::from(shown) / 100.0);
                let look = Look::of(ui);
                ui.painter().rect_filled(track, 1, look.overlay(0.18));
                let color = tone.unwrap_or(look.overlay(0.5));
                ui.painter().rect_filled(fill, 1, color);
            },
            |ui| {
                ui.label(small(&format!("{shown}%")).color(tone.unwrap_or(palette.text)));
            },
        );
    }
}
