mod native;

use super::{
    Action, BenchmarkEvent, Period, UsageView, compact_tokens, currency, dispatch, emit_benchmark,
    profile_json,
    surface::{Rect, px},
};
use crate::usage::ModelWatch;
use eframe::egui::{ComboBox, Context, Theme, Ui};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Layout {
    enabled: bool,
    show_tokens: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<Content>,
    period: TokenPeriod,
    position: Option<Position>,
}

impl Layout {
    fn content(&self) -> Content {
        self.content.unwrap_or(if self.show_tokens {
            Content::Tokens
        } else {
            Content::Icon
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Content {
    Icon,
    Tokens,
    Cost,
    Both,
}

impl Content {
    const CHOICES: [Self; 4] = [Self::Icon, Self::Tokens, Self::Cost, Self::Both];

    fn shows_tokens(self) -> bool {
        matches!(self, Self::Tokens | Self::Both)
    }

    fn shows_cost(self) -> bool {
        matches!(self, Self::Cost | Self::Both)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Icon => "Icon only",
            Self::Tokens => "Tokens",
            Self::Cost => "Estimated cost",
            Self::Both => "Tokens and estimated cost",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum TokenPeriod {
    #[default]
    Today,
    Month,
    AllTime,
}

impl TokenPeriod {
    const CHOICES: [Self; 3] = [Self::Today, Self::Month, Self::AllTime];

    fn usage_period(self) -> Period {
        match self {
            Self::Today => Period::Today,
            Self::Month => Period::Month,
            Self::AllTime => Period::AllTime,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Month => "This Month",
            Self::AllTime => "Total",
        }
    }
}

/// Distance across the space where the whole bubble fits, in thousandths.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct Position {
    display: String,
    x: u16,
    y: u16,
}

impl Position {
    fn from_bounds(display: String, work: Rect, bounds: Rect) -> Self {
        fn ratio(offset: i32, span: i32) -> u16 {
            if span <= 0 {
                return 0;
            }
            ((i64::from(offset.clamp(0, span)) * 1000 + i64::from(span) / 2) / i64::from(span))
                as u16
        }
        Self {
            display,
            x: ratio(bounds.x - work.x, work.width - bounds.width),
            y: ratio(bounds.y - work.y, work.height - bounds.height),
        }
    }
}

const ICON_SIZE: i32 = 34;

fn dimensions(work: Rect, dpi: u32, content: Content, cost_width: Option<i32>) -> (i32, i32) {
    let default_width = px(
        if content == Content::Icon {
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
    dark: bool,
    period: Option<Period>,
    tokens: Option<u128>,
    cost: Option<CostReadout>,
}

#[derive(PartialEq)]
struct CostReadout {
    currency: currency::Display,
    usd: f64,
    tokens: u128,
    unpriced: u128,
}

impl Readout {
    fn cost_text(&self) -> Option<String> {
        self.cost.as_ref().map(|cost| {
            cost.currency
                .reported_cost(cost.usd, cost.tokens, cost.unpriced)
        })
    }

    fn text(&self, content: Content) -> String {
        let tokens = || self.tokens.map_or_else(|| "—".into(), compact_tokens);
        match content {
            Content::Icon | Content::Tokens => tokens(),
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
    draft: Layout,
    message: Option<&'static str>,
    unreadable: bool,
    unavailable: bool,
    window: Option<native::Window>,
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
            draft: saved.clone(),
            saved,
            message: None,
            unreadable,
            unavailable: false,
            window: None,
            sender,
            benchmark,
        }
    }

    fn save(&mut self, layout: Layout) -> bool {
        match profile_json::write(&self.path, &layout) {
            Ok(()) => {
                self.saved = layout;
                self.unreadable = false;
                self.unavailable = false;
                self.message = Some("Floating bubble saved.");
                true
            }
            Err(_) => {
                self.message = Some("Could not save floating bubble settings.");
                false
            }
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
        if saved {
            self.draft.position.clone_from(&self.saved.position);
        } else if let Some(window) = &mut self.window {
            window.restore(&self.saved);
        }
        if self.benchmark {
            emit_benchmark(BenchmarkEvent::BubbleMoved { saved });
        }
    }

    pub(super) fn ui(&mut self, ui: &mut Ui) {
        ui.heading("Floating bubble");
        ui.checkbox(&mut self.draft.enabled, "Enable floating bubble");
        let mut content = self.draft.content();
        ComboBox::from_label("Bubble display")
            .selected_text(content.label())
            .show_ui(ui, |ui| {
                for choice in Content::CHOICES {
                    ui.selectable_value(&mut content, choice, choice.label());
                }
            });
        if content != self.draft.content() {
            self.draft.content = Some(content);
            self.draft.show_tokens = content.shows_tokens();
        }
        if content != Content::Icon {
            ComboBox::from_label("Usage period")
                .selected_text(self.draft.period.label())
                .show_ui(ui, |ui| {
                    for period in TokenPeriod::CHOICES {
                        ui.selectable_value(&mut self.draft.period, period, period.label());
                    }
                });
        }
        ui.label("Drag the bubble to move it. Click it to open Home. It hides on the display where an app is fullscreen.");
        if ui
            .add_enabled(
                self.draft.position.is_some(),
                eframe::egui::Button::new("Reset position"),
            )
            .clicked()
        {
            self.draft.position = None;
        }
        if ui
            .add_enabled(
                self.draft != self.saved || self.unreadable,
                eframe::egui::Button::new("Save floating bubble"),
            )
            .clicked()
        {
            self.save(self.draft.clone());
            ui.ctx().request_repaint();
        }
        if let Some(message) = if self.unavailable {
            Some("Could not open the floating bubble window.")
        } else {
            self.message.or(self
                .unreadable
                .then_some("Could not read saved floating bubble settings."))
        } {
            ui.label(message);
        }
    }

    pub(super) fn shows_month(&self) -> bool {
        self.saved.enabled
            && self.saved.content() != Content::Icon
            && self.saved.period == TokenPeriod::Month
    }

    pub(super) fn cost_watch(&self) -> ModelWatch {
        if !self.saved.enabled || !self.saved.content().shows_cost() {
            return ModelWatch::Off;
        }
        match self.saved.period {
            TokenPeriod::Today | TokenPeriod::Month => ModelWatch::Recent,
            TokenPeriod::AllTime => ModelWatch::Lifetime,
        }
    }

    pub(super) fn update<'a>(
        &mut self,
        ctx: &Context,
        currency: currency::Display,
        usage: impl FnOnce() -> UsageView<'a>,
    ) {
        if !self.saved.enabled {
            self.window = None;
            return;
        }
        if self.window.is_none() && !self.unavailable {
            let wake = ctx.clone();
            let sender = self.sender.clone();
            self.window = native::Window::new(self.benchmark, move |position| {
                dispatch(
                    &sender,
                    &wake,
                    position.map_or(Action::Show, Action::MoveBubble),
                );
            });
            self.unavailable = self.window.is_none();
        }
        if let Some(window) = &mut self.window {
            let content = self.saved.content();
            let period = (content != Content::Icon).then_some(self.saved.period.usage_period());
            let usage = period.map(|period| usage().for_period(period));
            let tokens = usage
                .as_ref()
                .and_then(|usage| usage.totals)
                .map(|counts| counts.into_iter().sum());
            let cost = usage.filter(|_| content.shows_cost()).and_then(|usage| {
                let (usd, unpriced) = usage.pricing?.pricing_totals();
                (usd.is_finite() && usd >= 0.0).then_some(CostReadout {
                    currency,
                    usd,
                    tokens: tokens?,
                    unpriced,
                })
            });
            window.update(
                &self.saved,
                Readout {
                    dark: ctx.theme() == Theme::Dark,
                    period,
                    tokens: tokens.filter(|_| content.shows_tokens()),
                    cost,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combined_bubble_keeps_tokens_visible_while_cost_reconciles() {
        let raw = r#"{"enabled":true,"showTokens":true,"content":"both","period":"month"}"#;
        let layout: Layout = serde_json::from_str(raw).unwrap();
        assert_eq!(layout.content(), Content::Both);
        assert_eq!(layout.period, TokenPeriod::Month);
        let reading = Readout {
            dark: false,
            period: Some(Period::Month),
            tokens: Some(660),
            cost: None,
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
        let saved = Position::from_bounds("display".into(), work, moved);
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
