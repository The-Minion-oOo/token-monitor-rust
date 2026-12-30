#[cfg_attr(not(windows), path = "unix/bubble.rs")]
mod native;

use super::{
    Action, BenchmarkEvent, Period, RangeUsage,
    appearance::Palette,
    composition::{self, Drawn, Part, Reader, Typing},
    currency, detail_tokens, dispatch, emit_benchmark,
    limit_readings::Quota,
    limit_settings, profile_json,
    surface::{Rect, px},
    surface_facts::Facts,
    tray::DISPLAY_LABELS,
};
use crate::desktop_locale::{self, Language, Text, language_of, phrase};
use crate::desktop_look::rows::{card, hero, surface, undo_choices, undo_menu};
use crate::desktop_ui::Compact;
use chrono::Utc;
use eframe::egui::{Context, Ui};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Instant;

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Layout {
    enabled: bool,
    #[serde(deserialize_with = "profile_json::read_known")]
    trigger: Trigger,
    show_tokens: bool,
    #[serde(
        deserialize_with = "profile_json::read_known",
        skip_serializing_if = "Option::is_none"
    )]
    content: Option<Content>,
    #[serde(deserialize_with = "profile_json::read_known")]
    period: TokenPeriod,
    position: Option<Position>,
    /// Replaces the text with a drawing.
    #[serde(
        deserialize_with = "composition::known_drawn",
        skip_serializing_if = "Option::is_none"
    )]
    drawn: Option<Drawn>,
    #[serde(
        deserialize_with = "composition::read_items",
        skip_serializing_if = "Option::is_none"
    )]
    items: Option<Vec<composition::Item>>,
}

impl Layout {
    fn content(&self) -> Content {
        if self.drawn.is_some() {
            return Content::Drawn;
        }
        self.content.unwrap_or(if self.show_tokens {
            Content::Tokens
        } else {
            Content::Icon
        })
    }

    fn items(&self) -> Vec<composition::Item> {
        self.items.clone().unwrap_or_else(composition::first_items)
    }

    /// The matching entry in `displays`.
    fn display(&self) -> usize {
        let content = match self.content() {
            Content::Icon => return 0,
            Content::Tokens => 0,
            Content::Cost => 1,
            Content::Both => 2,
            Content::Drawn => {
                let mut presets = Drawn::PRESETS.iter();
                let preset = presets.position(|(drawn, _)| Some(*drawn) == self.drawn);
                return FIRST_DRAWN + preset.unwrap_or(Drawn::PRESETS.len());
            }
        };
        1 + 3 * self.period as usize + content
    }

    fn set_display(&mut self, index: usize) {
        self.drawn = index.checked_sub(FIRST_DRAWN).map(|index| {
            let preset = Drawn::PRESETS.get(index);
            preset.map_or(Drawn::Custom, |(drawn, _)| *drawn)
        });
        if self.drawn.is_some() {
            return;
        }
        let content = if let Some(index) = index.checked_sub(1) {
            self.period = TokenPeriod::CHOICES[index / 3];
            [Content::Tokens, Content::Cost, Content::Both][index % 3]
        } else {
            Content::Icon
        };
        self.content = Some(content);
        self.show_tokens = content.shows_tokens();
    }
}

/// The icon and the nine usage texts come first.
const FIRST_DRAWN: usize = 10;

/// The tray's choices, with the icon first.
fn displays() -> Vec<&'static str> {
    let mut labels = DISPLAY_LABELS.to_vec();
    let icon = labels.remove(FIRST_DRAWN - 1 + Drawn::PRESETS.len());
    labels.insert(0, icon);
    labels
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Trigger {
    #[default]
    Click,
    Hover,
}

impl Trigger {
    fn label(self) -> &'static str {
        match self {
            Self::Click => "Click",
            Self::Hover => "Hover (preview)",
        }
    }
}

enum Event {
    Open,
    Move(Position),
    Preview(Rect),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Content {
    Icon,
    Tokens,
    Cost,
    Both,
    /// See `Layout::drawn`.
    #[serde(skip)]
    Drawn,
}

impl Content {
    /// Its width follows what it shows.
    fn grows(self) -> bool {
        self.shows_cost() || self == Self::Drawn
    }

    fn shows_tokens(self) -> bool {
        matches!(self, Self::Tokens | Self::Both)
    }

    fn shows_cost(self) -> bool {
        matches!(self, Self::Cost | Self::Both)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum TokenPeriod {
    #[default]
    Today,
    Month,
    AllTime,
}

impl TokenPeriod {
    pub(super) const CHOICES: [Self; 3] = [Self::Today, Self::Month, Self::AllTime];

    pub(super) fn usage_period(self) -> Period {
        match self {
            Self::Today => Period::Today,
            Self::Month => Period::Month,
            Self::AllTime => Period::AllTime,
        }
    }
}

/// Distance across the space where the whole bubble fits, in thousandths.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct Position {
    display: String,
    x: u16,
    y: u16,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    full_display: bool,
}

impl Position {
    fn area(position: Option<&Self>, work: Rect, bounds: Rect) -> Rect {
        if position.is_some_and(|position| !position.full_display) {
            work
        } else {
            bounds
        }
    }

    fn from_bounds(display: String, area: Rect, bounds: Rect, full_display: bool) -> Self {
        fn ratio(offset: i32, span: i32) -> u16 {
            if span <= 0 {
                return 0;
            }
            ((i64::from(offset.clamp(0, span)) * 1000 + i64::from(span) / 2) / i64::from(span))
                as u16
        }
        Self {
            display,
            x: ratio(bounds.x - area.x, area.width - bounds.width),
            y: ratio(bounds.y - area.y, area.height - bounds.height),
            full_display,
        }
    }
}

const ICON_SIZE: i32 = 34;

fn dimensions(work: Rect, dpi: u32, content: Content, cost_width: Option<i32>) -> (i32, i32) {
    let default_width = px(
        if matches!(content, Content::Icon | Content::Drawn) {
            ICON_SIZE
        } else {
            78
        },
        dpi,
    );
    (
        cost_width
            .unwrap_or(default_width)
            .max(default_width)
            .min(work.width),
        px(ICON_SIZE, dpi).min(work.height),
    )
}

fn placement(
    work: Rect,
    dpi: u32,
    content: Content,
    cost_width: Option<i32>,
    position: Option<&Position>,
) -> Rect {
    let (width, height) = dimensions(work, dpi, content, cost_width);
    let (x, y) = position.map_or((1000, 500), |saved| (saved.x.min(1000), saved.y.min(1000)));
    let offset = |span, fraction| ((i64::from(span) * i64::from(fraction) + 500) / 1000) as i32;
    Rect {
        x: work.x + offset(work.width - width, x),
        y: work.y + offset(work.height - height, y),
        width,
        height,
    }
}

#[derive(PartialEq)]
struct Readout {
    palette: Palette,
    scope: Option<&'static str>,
    period: Option<Period>,
    tokens: Option<u128>,
    compact: Compact,
    cost: Option<CostReadout>,
    parts: Vec<Part>,
}

#[derive(PartialEq)]
struct CostReadout {
    language: Language,
    currency: currency::Display,
    usd: f64,
    tokens: u128,
    unpriced: u128,
}

impl Readout {
    fn cost_text(&self) -> Option<String> {
        self.cost.as_ref().map(|cost| {
            cost.currency
                .reported_cost(cost.language, cost.usd, cost.tokens, cost.unpriced)
        })
    }

    fn text(&self, content: Content) -> String {
        let tokens = || {
            let count = |tokens| self.compact.tray_count(tokens);
            self.tokens.map_or_else(|| "—".into(), count)
        };
        match content {
            Content::Icon | Content::Tokens | Content::Drawn => tokens(),
            Content::Cost => self.cost_text().unwrap_or_else(|| "—".into()),
            Content::Both => {
                let cost = self.cost_text();
                format!("{} · {}", tokens(), cost.as_deref().unwrap_or("—"))
            }
        }
    }
}

pub(super) struct Bubble {
    path: PathBuf,
    saved: Layout,
    message: Option<&'static str>,
    unreadable: bool,
    unavailable: bool,
    /// The window mode allows a bubble.
    available: bool,
    typing: Typing,
    window: Option<native::Window>,
    /// What the preview in Settings shows.
    parts: Vec<Part>,
    last_style: Option<(Palette, Language, currency::Display, bool, bool)>,
    expiry: Option<Instant>,
    dirty: bool,
    sender: Sender<Action>,
    benchmark: bool,
}

impl Bubble {
    pub(super) fn open(root: &Path, sender: Sender<Action>, benchmark: bool) -> Self {
        let path = root.join("floating-bubble.json");
        let loaded = profile_json::read::<Layout>(&path);
        let unreadable = loaded.is_err();
        let saved = loaded.unwrap_or_default();
        Self {
            path,
            saved,
            message: None,
            unreadable,
            unavailable: false,
            available: true,
            typing: Typing::default(),
            window: None,
            parts: Vec::new(),
            last_style: None,
            expiry: None,
            dirty: true,
            sender,
            benchmark,
        }
    }

    /// Whether it is on the desktop, so the window can go back into it.
    pub(super) fn shown(&self) -> bool {
        self.window.is_some()
    }

    pub(super) fn enabled(&self) -> bool {
        self.saved.enabled
    }

    /// The Codex quota, the Claude quota and the live rate, when it shows them.
    pub(super) fn wants(&self) -> [bool; 3] {
        let shown = self.enabled() && self.available && !self.unavailable;
        let drawn = self.saved.drawn.filter(|_| shown);
        drawn.map_or([false; 3], |drawn| drawn.wants(&self.saved.items()))
    }

    pub(super) fn invalidate(&mut self) {
        self.dirty = true;
    }

    fn save(&mut self, layout: Layout) -> bool {
        self.typing.take();
        self.dirty = true;
        let result = profile_json::save_items(
            &self.path,
            &layout,
            &mut self.unreadable,
            profile_json::read,
        );
        let Ok((loaded, message)) = result else {
            self.message = Some("Could not save floating bubble settings.");
            return false;
        };
        let written = loaded.is_none();
        self.message = message;
        self.saved = loaded.unwrap_or(layout);
        self.unavailable = false;
        written
    }

    /// Writes the text typed since the last save.
    pub(super) fn flush(&mut self) {
        if self.typing.take() {
            self.save(self.saved.clone());
        }
    }

    pub(super) fn move_to(&mut self, position: Position) {
        if !self.saved.enabled {
            return;
        }
        let saved = self.save(Layout {
            position: Some(position),
            ..self.saved.clone()
        });
        if !saved && let Some(window) = &mut self.window {
            window.restore(&self.saved);
        }
        if self.benchmark {
            emit_benchmark(BenchmarkEvent::BubbleMoved { saved });
        }
    }

    /// Returns whether the bubble now needs other readings.
    pub(super) fn ui(&mut self, ui: &mut Ui, quotas: &[Quota]) -> bool {
        let wanted = self.wants();
        let mut next = self.saved.clone();
        let mut chosen = false;
        let displays = displays();
        let label = displays[next.display()];
        let title = desktop_locale::text(ui, Text::FloatingBubble);
        hero(
            ui,
            title,
            "Collapse the widget into a slim draggable mini-window; click it to reopen.",
            &[next.trigger.label(), label]
                .map(|text| phrase(ui, text))
                .join(" · "),
            &mut next.enabled,
        );
        surface(ui, next.enabled, |ui| {
            card(ui, "Display & trigger", |ui| {
                let triggers = [Trigger::Click, Trigger::Hover].map(|item| (item, item.label()));
                let first = Layout::default();
                chosen |= undo_choices(ui, "Open on", &mut next.trigger, &triggers, first.trigger);
                let mut index = next.display();
                let all = 0..displays.len();
                let name = |index: usize| displays[index];
                let first = first.display();
                if undo_menu(ui, "Bubble display", &mut index, all, name, first) {
                    chosen = true;
                    next.set_display(index);
                }
                if next.drawn == Some(Drawn::Custom)
                    && let Some(items) = composition::editor(
                        ui,
                        "bubble-items",
                        "Live preview",
                        &next.items(),
                        &self.parts,
                        quotas,
                        composition::Look::on_card,
                    )
                {
                    next.items = Some(items);
                }
                if next.drawn != Some(Drawn::Custom) {
                    let parts = match next.drawn {
                        Some(_) if next.enabled => &self.parts[..],
                        _ => &[],
                    };
                    if composition::preview(
                        ui,
                        "bubble",
                        "Live preview",
                        parts,
                        composition::picture,
                        composition::Look::on_bubble,
                    ) {
                        chosen = true;
                        next.drawn = Some(Drawn::Custom);
                    }
                }
                if next.position.is_some() && ui.button(phrase(ui, "Reset position")).clicked() {
                    next.position = None;
                }
            });
        });
        if next != self.saved || (self.unreadable && chosen) {
            if !self.unreadable && next.items != self.saved.items && self.typing.wait(ui.ctx()) {
                self.saved = next;
                self.dirty = true;
            } else {
                self.save(next);
            }
            ui.ctx().request_repaint();
        }
        if let Some(message) = if self.unavailable {
            Some("Could not open the floating bubble window.")
        } else {
            self.message.or(self
                .unreadable
                .then_some("Could not read saved floating bubble settings."))
        } {
            ui.label(phrase(ui, message));
        }
        self.wants() != wanted
    }

    pub(super) fn update<'a>(
        &mut self,
        ctx: &Context,
        currency: currency::Display,
        available: bool,
        keep_above_taskbar: bool,
        facts: impl FnOnce() -> Facts<'a>,
    ) {
        if self.typing.due(ctx) {
            self.save(self.saved.clone());
        }
        self.available = available;
        if !self.saved.enabled {
            self.window = None;
            self.dirty = true;
            return;
        }
        let palette = Palette::active(ctx);
        let show_used = limit_settings::show_used(ctx);
        let language = language_of(ctx);
        let style = (palette, language, currency, show_used, available);
        let now = Instant::now();
        let wake = |expiry: Option<Instant>| {
            if let Some(expiry) = expiry.filter(|_| available) {
                ctx.request_repaint_after(expiry.saturating_duration_since(now));
            }
        };
        if !self.dirty
            && self.last_style == Some(style)
            && self.expiry.is_none_or(|expiry| now < expiry)
        {
            wake(self.expiry);
            if let Some(window) = &mut self.window {
                window.keep_above_taskbar(keep_above_taskbar);
                window.settle();
            }
            return;
        }
        self.dirty = false;
        self.last_style = Some(style);
        // The preview in Settings shows a drawing even without the bubble.
        let facts = (self.saved.drawn.is_some() || available).then(facts);
        let drawing = self.saved.drawn.zip(facts.as_ref()).map(|(drawn, facts)| {
            let reader = Reader {
                facts,
                currency,
                show_used,
                now: Utc::now(),
            };
            let items = self.saved.items();
            let scope = drawn
                .shows_usage(&items)
                .then(|| facts.all_devices_scope(language, None))
                .flatten();
            (reader.resolve(drawn, &items, true), scope)
        });
        self.expiry = drawing.as_ref().and_then(|(drawing, _)| drawing.next);
        if let Some((drawing, _)) = &drawing {
            self.parts.clone_from(&drawing.parts);
        }
        if !available {
            self.window = None;
            return;
        }
        if self.window.is_none() && !self.unavailable {
            let root = ctx.clone();
            let sender = self.sender.clone();
            self.window = native::Window::new(self.benchmark, move |event| {
                let action = match event {
                    Event::Open => Action::Show,
                    Event::Move(position) => Action::MoveBubble(position),
                    Event::Preview(bounds) => Action::PreviewBubble(bounds),
                };
                dispatch(&sender, &root, action);
            });
            self.unavailable = self.window.is_none();
        }
        if let Some(window) = &mut self.window {
            window.keep_above_taskbar(keep_above_taskbar);
            let content = self.saved.content();
            if let Some((drawing, scope)) = drawing {
                wake(self.expiry);
                let data = Readout {
                    palette,
                    scope,
                    period: None,
                    tokens: None,
                    compact: Compact::default(),
                    cost: None,
                    parts: drawing.parts,
                };
                window.update(&self.saved, data);
                return;
            }
            let period = (content != Content::Icon).then_some(self.saved.period.usage_period());
            let facts = facts.expect("available bubble has readouts");
            let usage = period.map(|period| {
                let mut usage = facts.usage;
                if !facts.fresh.recent {
                    usage.recent = None;
                }
                usage.for_period(period)
            });
            let tokens = usage.as_ref().and_then(RangeUsage::tokens);
            let cost = usage.filter(|_| content.shows_cost()).and_then(|usage| {
                let (usd, unpriced) = usage.pricing?.pricing_totals();
                (usd.is_finite() && usd >= 0.0).then_some(CostReadout {
                    language,
                    currency,
                    usd,
                    tokens: tokens?,
                    unpriced,
                })
            });
            window.update(
                &self.saved,
                Readout {
                    palette,
                    scope: period.and_then(|_| facts.all_devices_scope(language, period)),
                    period,
                    tokens: tokens.filter(|_| content.shows_tokens()),
                    compact: detail_tokens::compact(ctx),
                    cost,
                    parts: Vec::new(),
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_after_a_failed_read_keeps_the_original_file() {
        use std::os::windows::fs::OpenOptionsExt;

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("floating-bubble.json");
        let saved = br#"{"enabled":true}"#;
        std::fs::write(&path, saved).unwrap();
        let locked = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let (sender, _) = std::sync::mpsc::channel();
        let mut bubble = Bubble::open(root.path(), sender.clone(), true);
        assert!(!bubble.save(Layout::default()));
        drop(locked);
        assert!(!bubble.save(Layout::default()));
        assert!(bubble.saved.enabled);
        assert_eq!(std::fs::read(&path).unwrap(), saved);

        std::fs::write(&path, "{").unwrap();
        let mut bubble = Bubble::open(root.path(), sender, true);
        assert!(bubble.save(Layout::default()));
        let kept = root.path().join("floating-bubble.unreadable-1.json");
        assert_eq!(std::fs::read(kept).unwrap(), b"{");
        assert_eq!(
            profile_json::read::<Layout>(&path).unwrap(),
            Layout::default()
        );
    }

    #[test]
    fn combined_bubble_keeps_tokens_visible_while_cost_reconciles() {
        let raw = r#"{"enabled":true,"showTokens":true,"content":"both","period":"month"}"#;
        let layout: Layout = serde_json::from_str(raw).unwrap();
        assert_eq!(layout.content(), Content::Both);
        assert_eq!(layout.period, TokenPeriod::Month);
        let reading = Readout {
            scope: None,
            palette: Palette::for_dark(false),
            period: Some(Period::Month),
            tokens: Some(660),
            compact: Compact::default(),
            cost: None,
            parts: Vec::new(),
        };
        assert_eq!(reading.text(layout.content()), "660 · —");
    }

    #[test]
    fn saved_bubble_token_count_defaults_to_today_and_preserves_position() {
        let old =
            r#"{"enabled":true,"showTokens":true,"position":{"display":"test","x":500,"y":250}}"#;
        let mut layout: Layout = serde_json::from_str(old).unwrap();
        assert!(layout.enabled && layout.show_tokens);
        assert_eq!(layout.content(), Content::Tokens);
        let position = layout.position.clone().unwrap();
        assert_eq!(layout.period, TokenPeriod::Today);
        for period in TokenPeriod::CHOICES {
            layout.period = period;
            let restored: Layout =
                serde_json::from_value(serde_json::to_value(&layout).unwrap()).unwrap();
            assert_eq!(restored.period, period);
            assert_eq!(restored.position, Some(position.clone()));
        }
        layout.content = Some(Content::Cost);
        layout.show_tokens = false;
        let restored: Layout =
            serde_json::from_value(serde_json::to_value(&layout).unwrap()).unwrap();
        assert_eq!(restored.content(), Content::Cost);
        assert_eq!(restored.position, Some(position));
    }

    #[test]
    fn hover_trigger_and_each_display_reopen_with_older_settings_intact() {
        let old: Layout = serde_json::from_str(r#"{"enabled":true,"showTokens":true}"#).unwrap();
        assert_eq!(old.trigger, Trigger::Click);
        assert_eq!(displays()[old.display()], "Tokens Today");
        assert_eq!(displays()[Layout::default().display()], "Icon only");
        let root = tempfile::tempdir().unwrap();
        let (sender, _) = std::sync::mpsc::channel();
        let mut bubble = Bubble::open(root.path(), sender.clone(), false);
        for index in 0..displays().len() {
            let mut next = Layout {
                trigger: Trigger::Hover,
                ..old.clone()
            };
            next.set_display(index);
            assert!(bubble.save(next.clone()));
            let reopened = Bubble::open(root.path(), sender.clone(), false);
            assert_eq!(reopened.saved, next);
            assert_eq!(reopened.saved.display(), index);
        }
    }

    #[test]
    fn a_custom_drawing_reopens_and_older_files_keep_their_text() {
        let old = r#"{"enabled":true,"showTokens":true,"content":"both","period":"month"}"#;
        let layout: Layout = serde_json::from_str(old).unwrap();
        assert_eq!(displays()[layout.display()], "Tokens + Cost This Month");
        let written = serde_json::to_string(&layout).unwrap();
        assert!(!written.contains("drawn") && !written.contains("items"));

        let newer = r#"{"enabled":true,"trigger":"shake","content":"map","period":"decade"}"#;
        let layout: Layout = serde_json::from_str(newer).unwrap();
        let kept = Layout {
            enabled: true,
            ..Layout::default()
        };
        assert_eq!(layout, kept);
        let newer = r#"{"content":"cost","drawn":"hologram","items":[{"style":"hologram"}]}"#;
        let layout: Layout = serde_json::from_str(newer).unwrap();
        assert_eq!(displays()[layout.display()], "Cost Today ($1.23)");
        assert!(layout.items().is_empty());

        let root = tempfile::tempdir().unwrap();
        let (sender, _) = std::sync::mpsc::channel();
        let mut bubble = Bubble::open(root.path(), sender.clone(), false);
        assert_eq!(bubble.wants(), [false; 3]);
        assert!(bubble.save(Layout {
            enabled: true,
            drawn: Some(Drawn::Custom),
            items: Some(composition::tests::every_style()[..12].to_vec()),
            ..Layout::default()
        }));
        assert_eq!(bubble.wants(), [true; 3]);
        let reopened = Bubble::open(root.path(), sender, false);
        assert_eq!(reopened.saved, bubble.saved);
        let labels = crate::desktop_look::rows::drawn(|ui| {
            let mut bubble = Bubble::open(root.path(), std::sync::mpsc::channel().0, false);
            assert!(!bubble.ui(ui, &[]));
        });
        assert!(labels.contains_key("Add display item") && labels.contains_key("Live preview"));
    }

    #[test]
    fn a_drag_keeps_the_items_of_a_newer_version_beside_the_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("floating-bubble.json");
        let newer = r#"{"enabled":true,"drawn":"custom","items":[{"style":"hologram"}]}"#;
        std::fs::write(&path, newer).unwrap();
        let mut bubble = Bubble::open(root.path(), std::sync::mpsc::channel().0, false);
        for x in [100, 200] {
            bubble.move_to(Position {
                display: "display".into(),
                x,
                y: 500,
                full_display: true,
            });
            assert_eq!(bubble.message.is_some(), x == 100);
        }
        let kept = |number| {
            root.path()
                .join(format!("floating-bubble.newer-{number}.json"))
        };
        assert_eq!(std::fs::read_to_string(kept(1)).unwrap(), newer);
        assert!(!kept(2).exists());
        let saved = profile_json::read::<Layout>(&path).unwrap();
        assert_eq!(saved.position.unwrap().x, 200);
    }

    #[test]
    fn an_unavailable_bubble_reads_nothing_and_still_saves_and_previews() {
        use crate::windows::surface_facts::tests::with_facts;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("floating-bubble.json");
        let mut bubble = Bubble::open(root.path(), std::sync::mpsc::channel().0, false);
        assert!(bubble.save(Layout {
            enabled: true,
            drawn: Some(Drawn::Custom),
            items: Some(composition::tests::every_style()[..12].to_vec()),
            ..Layout::default()
        }));
        let ctx = composition::tests::typing();
        let currency = currency::Settings::open(root.path()).display();
        let update = |bubble: &mut Bubble| {
            with_facts(None, |facts| {
                bubble.update(&ctx, currency, false, false, || Facts { ..*facts });
            });
        };
        update(&mut bubble);
        assert_eq!(bubble.wants(), [false; 3]);
        assert!(!bubble.parts.is_empty());
        // The next frame draws nothing again until something has changed.
        bubble.parts.clear();
        update(&mut bubble);
        assert!(bubble.parts.is_empty());
        bubble.invalidate();
        update(&mut bubble);
        assert!(!bubble.parts.is_empty());

        // Typed text is written after a pause or on the way out.
        let written = || profile_json::read::<Layout>(&path).unwrap().items;
        for leaving in [false, true] {
            let ctx = composition::tests::typing();
            assert!(bubble.typing.wait(&ctx));
            bubble.typing.end_in(std::time::Duration::from_secs(600));
            bubble.saved.items.as_mut().unwrap().pop();
            update(&mut bubble);
            assert_ne!(written(), bubble.saved.items);
            if leaving {
                bubble.flush();
            } else {
                bubble.typing.end_in(std::time::Duration::ZERO);
                update(&mut bubble);
            }
            assert_eq!(written(), bubble.saved.items);
        }
    }

    #[test]
    fn drag_position_round_trips_and_scales_with_display() {
        let work = Rect {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1040,
        };
        let moved = Rect {
            x: -1230,
            y: 370,
            width: 34,
            height: 34,
        };
        let saved = Position::from_bounds("display".into(), work, moved, false);
        let restored = placement(work, 96, Content::Icon, None, Some(&saved));
        assert!((restored.x - moved.x).abs() <= 1 && (restored.y - moved.y).abs() <= 1);
        let enlarged = Rect {
            x: 0,
            y: -1080,
            width: 2560,
            height: 1440,
        };
        let dpi_placement = placement(enlarged, 144, Content::Tokens, None, Some(&saved));
        assert_eq!((dpi_placement.width, dpi_placement.height), (117, 51));
        assert!(enlarged.contains(dpi_placement.x, dpi_placement.y));
        assert!(enlarged.contains(
            dpi_placement.x + dpi_placement.width - 1,
            dpi_placement.y + dpi_placement.height - 1
        ));
    }

    #[test]
    fn a_drag_uses_the_full_monitor_and_old_positions_keep_their_work_area() {
        let monitor = Rect {
            x: -1000,
            y: 0,
            width: 1000,
            height: 700,
        };
        let work = Rect {
            height: 650,
            ..monitor
        };
        let old: Position =
            serde_json::from_str(r#"{"display":"left","x":1000,"y":1000}"#).unwrap();
        let old_bounds = placement(
            Position::area(Some(&old), work, monitor),
            96,
            Content::Icon,
            None,
            Some(&old),
        );
        assert_eq!(old_bounds.y + old_bounds.height, 650);
        let now = placement(monitor, 96, Content::Icon, None, Some(&old));
        let saved = Position::from_bounds("left".into(), monitor, now, true);
        let restored = placement(
            Position::area(Some(&saved), work, monitor),
            96,
            Content::Icon,
            None,
            Some(&saved),
        );
        assert_eq!(restored.y + restored.height, 700);
        assert_eq!(restored, now);
    }

    #[test]
    fn default_and_saved_extremes_keep_the_bubble_inside_work_area() {
        let work = Rect {
            x: 1920,
            y: -200,
            width: 100,
            height: 40,
        };
        let start = placement(work, 96, Content::Icon, None, None);
        assert_eq!(start.values(), [1986, -197, 34, 34]);
        let saved = Position {
            display: "display".into(),
            x: 65535,
            y: 65535,
            full_display: false,
        };
        assert_eq!(
            placement(work, 192, Content::Tokens, None, Some(&saved)),
            work
        );
    }

    #[test]
    fn icon_bubble_scales_evenly_until_limited_by_the_work_area() {
        let work = Rect {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1040,
        };
        for (dpi, size) in [(96, 34), (120, 43), (144, 51)] {
            assert_eq!(dimensions(work, dpi, Content::Icon, None), (size, size));
        }
        let small = Rect {
            width: 30,
            height: 20,
            ..work
        };
        assert_eq!(placement(small, 144, Content::Icon, None, None), small);
    }
}
